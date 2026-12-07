use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::flight::{FlightError, FlightOutcome};

type Shared<T> = Option<Result<T, FlightError>>;
type SharedState<K, T> = Arc<Mutex<AsyncState<K, T>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CancelPolicy {
    #[default]
    DetachOnCancel,
    AbortWhenAbandoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitLimit {
    Timeout(Duration),
    Deadline(Instant),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlightOptions {
    pub cancel: CancelPolicy,
    pub wait_limit: Option<WaitLimit>,
}

impl FlightOptions {
    pub const fn detach() -> Self {
        Self {
            cancel: CancelPolicy::DetachOnCancel,
            wait_limit: None,
        }
    }

    pub const fn abort_when_abandoned() -> Self {
        Self {
            cancel: CancelPolicy::AbortWhenAbandoned,
            wait_limit: None,
        }
    }

    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.wait_limit = Some(WaitLimit::Timeout(timeout));
        self
    }

    #[must_use]
    pub const fn with_deadline(mut self, deadline: Instant) -> Self {
        self.wait_limit = Some(WaitLimit::Deadline(deadline));
        self
    }
}

struct FlightControl {
    waiters: usize,
    abort_when_abandoned: bool,
    aborted: bool,
    abort: Option<AbortHandle>,
}

type SharedControl = Arc<Mutex<FlightControl>>;

struct Call<T> {
    id: u64,
    rx: watch::Receiver<Shared<T>>,
    control: SharedControl,
}

struct AsyncState<K, T> {
    next_id: u64,
    calls: HashMap<K, Call<T>>,
}

pub struct SingleFlight<K, T> {
    state: SharedState<K, T>,
}

impl<K, T> fmt::Debug for SingleFlight<K, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("SingleFlight");
        match try_lock_async(&self.state) {
            Some(state) => debug.field("inflight", &state.calls.len()),
            None => debug.field("inflight", &"<locked>"),
        };
        debug.finish()
    }
}

impl<K, T> Default for SingleFlight<K, T>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

struct TaskGuard<K: Eq + Hash, T> {
    state: SharedState<K, T>,
    key: K,
    id: u64,
    tx: watch::Sender<Shared<T>>,
    control: SharedControl,
    completed: bool,
}

impl<K: Eq + Hash, T> TaskGuard<K, T> {
    fn complete(mut self, value: T) {
        self.completed = true;
        remove_if_same(&self.state, &self.key, self.id);
        let _ = self.tx.send_replace(Some(Ok(value)));
    }
}

impl<K: Eq + Hash, T> Drop for TaskGuard<K, T> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        remove_if_same(&self.state, &self.key, self.id);
        let error = if lock_async(&self.control).aborted {
            FlightError::Abandoned
        } else {
            FlightError::Panicked
        };
        let _ = self.tx.send_replace(Some(Err(error)));
    }
}

struct Waiter<K: Eq + Hash, T> {
    state: SharedState<K, T>,
    key: K,
    id: u64,
    rx: watch::Receiver<Shared<T>>,
    control: SharedControl,
    coalesced: bool,
    done: bool,
}

impl<K: Eq + Hash + Send, T: Clone + Send + Sync> Waiter<K, T> {
    async fn wait(mut self, limit: Option<WaitLimit>) -> Result<FlightOutcome<T>, FlightError> {
        let received = self.rx.wait_for(Option::is_some);
        let waited = match limit {
            Some(WaitLimit::Timeout(duration)) => tokio::time::timeout(duration, received)
                .await
                .map_err(|_| FlightError::TimedOut)?,
            Some(WaitLimit::Deadline(deadline)) => tokio::time::timeout_at(deadline, received)
                .await
                .map_err(|_| FlightError::TimedOut)?,
            None => received.await,
        };
        let result = waited
            .map_err(|_| FlightError::Abandoned)?
            .clone()
            .unwrap_or(Err(FlightError::Abandoned));
        self.done = true;
        result.map(|value| FlightOutcome {
            value,
            coalesced: self.coalesced,
        })
    }
}

impl FlightControl {
    fn detach_waiter(&mut self) -> bool {
        self.waiters = self.waiters.saturating_sub(1);
        if self.waiters != 0 || !self.abort_when_abandoned {
            return false;
        }
        self.aborted = true;
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        true
    }
}

impl<K: Eq + Hash, T> Drop for Waiter<K, T> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let abandoned = lock_async(&self.control).detach_waiter();
        if abandoned {
            remove_if_same(&self.state, &self.key, self.id);
        }
    }
}

enum Acquired<K: Eq + Hash, T> {
    Joined(Waiter<K, T>),
    Started(Waiter<K, T>, TaskGuard<K, T>),
}

impl<K, T> SingleFlight<K, T>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
{
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(AsyncState {
                next_id: 0,
                calls: HashMap::new(),
            })),
        }
    }

    pub async fn run<F, Fut>(
        &self,
        key: K,
        options: FlightOptions,
        work: F,
    ) -> Result<FlightOutcome<T>, FlightError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let waiter = match self.acquire(key, options.cancel) {
            Acquired::Joined(waiter) => waiter,
            Acquired::Started(waiter, guard) => {
                let fut = work();
                let handle = tokio::spawn(async move {
                    let value = fut.await;
                    guard.complete(value);
                });
                if options.cancel == CancelPolicy::AbortWhenAbandoned {
                    attach_abort(&waiter.control, handle.abort_handle());
                }
                waiter
            }
        };
        waiter.wait(options.wait_limit).await
    }

    pub fn retain(&self, mut keep: impl FnMut(&K) -> bool) {
        lock_async(&self.state).calls.retain(|key, _| keep(key));
    }

    pub fn len(&self) -> usize {
        lock_async(&self.state).calls.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn acquire(&self, key: K, cancel: CancelPolicy) -> Acquired<K, T> {
        let mut state = lock_async(&self.state);
        if let Some(waiter) = self.try_join(&state, &key, cancel) {
            return Acquired::Joined(waiter);
        }
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let (tx, rx) = watch::channel(None);
        let control = Arc::new(Mutex::new(FlightControl {
            waiters: 1,
            abort_when_abandoned: cancel == CancelPolicy::AbortWhenAbandoned,
            aborted: false,
            abort: None,
        }));
        state.calls.insert(
            key.clone(),
            Call {
                id,
                rx: rx.clone(),
                control: Arc::clone(&control),
            },
        );
        let guard = TaskGuard {
            state: Arc::clone(&self.state),
            key: key.clone(),
            id,
            tx,
            control: Arc::clone(&control),
            completed: false,
        };
        let waiter = Waiter {
            state: Arc::clone(&self.state),
            key,
            id,
            rx,
            control,
            coalesced: false,
            done: false,
        };
        Acquired::Started(waiter, guard)
    }

    fn try_join(
        &self,
        state: &AsyncState<K, T>,
        key: &K,
        cancel: CancelPolicy,
    ) -> Option<Waiter<K, T>> {
        let call = state.calls.get(key)?;
        let mut control = lock_async(&call.control);
        if control.aborted {
            return None;
        }
        control.waiters += 1;
        if cancel == CancelPolicy::DetachOnCancel {
            control.abort_when_abandoned = false;
        }
        drop(control);
        Some(Waiter {
            state: Arc::clone(&self.state),
            key: key.clone(),
            id: call.id,
            rx: call.rx.clone(),
            control: Arc::clone(&call.control),
            coalesced: true,
            done: false,
        })
    }
}

fn attach_abort(control: &SharedControl, abort: AbortHandle) {
    let mut control = lock_async(control);
    if control.aborted {
        abort.abort();
    } else {
        control.abort = Some(abort);
    }
}

fn lock_async<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn try_lock_async<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

fn remove_if_same<K: Eq + Hash, T>(state: &Mutex<AsyncState<K, T>>, key: &K, id: u64) {
    let mut state = lock_async(state);
    if state.calls.get(key).is_some_and(|call| call.id == id) {
        state.calls.remove(key);
    }
}
