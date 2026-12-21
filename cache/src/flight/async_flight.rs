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

type FlightResult<T> = Result<FlightOutcome<T>, FlightError>;
type Started<C, W> = (Arc<FlightContext<C>>, W);
type Shared<T> = Option<Result<T, FlightError>>;
type Registry<K, T, C> = Mutex<Calls<K, T, C>>;
type SharedState<K, T, C> = Arc<Registry<K, T, C>>;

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

pub struct FlightContext<C> {
    data: C,
    control: Mutex<FlightControl>,
}

impl<C> FlightContext<C> {
    pub const fn data(&self) -> &C {
        &self.data
    }

    pub fn is_abandoned(&self) -> bool {
        lock_async(&self.control).aborted
    }
}

impl<C> fmt::Debug for FlightContext<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlightContext").finish_non_exhaustive()
    }
}

struct Call<T, C> {
    rx: watch::Receiver<Shared<T>>,
    context: Arc<FlightContext<C>>,
}

type Calls<K, T, C> = HashMap<K, Call<T, C>>;

pub struct SingleFlight<K, T, C = ()> {
    state: SharedState<K, T, C>,
}

impl<K, T, C> fmt::Debug for SingleFlight<K, T, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("SingleFlight");
        match try_lock_async(&self.state) {
            Some(calls) => debug.field("inflight", &calls.len()),
            None => debug.field("inflight", &"<locked>"),
        };
        debug.finish()
    }
}

impl<K, T, C> Default for SingleFlight<K, T, C>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
    C: Send + Sync + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

struct TaskGuard<K: Eq + Hash, T, C> {
    state: SharedState<K, T, C>,
    key: K,
    tx: watch::Sender<Shared<T>>,
    context: Arc<FlightContext<C>>,
    completed: bool,
}

impl<K: Eq + Hash, T, C> TaskGuard<K, T, C> {
    fn complete(mut self, value: T) {
        self.completed = true;
        remove_if_same(&self.state, &self.key, &self.context);
        let _ = self.tx.send_replace(Some(Ok(value)));
    }
}

impl<K: Eq + Hash, T, C> Drop for TaskGuard<K, T, C> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        remove_if_same(&self.state, &self.key, &self.context);
        let error = if self.context.is_abandoned() {
            FlightError::Abandoned
        } else {
            FlightError::Panicked
        };
        let _ = self.tx.send_replace(Some(Err(error)));
    }
}

struct Waiter<K: Eq + Hash, T, C> {
    state: SharedState<K, T, C>,
    key: K,
    rx: watch::Receiver<Shared<T>>,
    context: Arc<FlightContext<C>>,
    coalesced: bool,
    done: bool,
}

impl<K: Eq + Hash + Send, T: Clone + Send + Sync, C: Send + Sync> Waiter<K, T, C> {
    async fn wait(mut self, limit: Option<WaitLimit>) -> FlightResult<T> {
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

impl<K: Eq + Hash, T, C> Drop for Waiter<K, T, C> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let abandoned = lock_async(&self.context.control).detach_waiter();
        if abandoned {
            remove_if_same(&self.state, &self.key, &self.context);
        }
    }
}

enum Acquired<K: Eq + Hash, T, C> {
    Joined(Waiter<K, T, C>),
    Started(Waiter<K, T, C>, TaskGuard<K, T, C>),
}

impl<K, T> SingleFlight<K, T>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
{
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
        self.launch(key, options.cancel, |_| work())
            .wait(options.wait_limit)
            .await
    }
}

impl<K, T, C> SingleFlight<K, T, C>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
    C: Send + Sync + 'static,
{
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn start_with<F, Fut>(
        &self,
        key: K,
        options: FlightOptions,
        work: F,
    ) -> Started<C, impl Future<Output = FlightResult<T>> + Send + 'static>
    where
        C: Default,
        F: FnOnce(Arc<FlightContext<C>>) -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let waiter = self.launch(key, options.cancel, |context| work(Arc::clone(context)));
        (Arc::clone(&waiter.context), waiter.wait(options.wait_limit))
    }

    fn launch<F, Fut>(&self, key: K, cancel: CancelPolicy, work: F) -> Waiter<K, T, C>
    where
        C: Default,
        F: FnOnce(&Arc<FlightContext<C>>) -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        match self.acquire(key, cancel, C::default()) {
            Acquired::Joined(waiter) => waiter,
            Acquired::Started(waiter, guard) => {
                let fut = work(&waiter.context);
                let handle = tokio::spawn(async move {
                    let value = fut.await;
                    guard.complete(value);
                });
                if cancel == CancelPolicy::AbortWhenAbandoned {
                    attach_abort(&waiter.context.control, handle.abort_handle());
                }
                waiter
            }
        }
    }

    pub fn retain(&self, mut keep: impl FnMut(&K) -> bool) {
        lock_async(&self.state).retain(|key, _| keep(key));
    }

    pub fn len(&self) -> usize {
        lock_async(&self.state).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn acquire(&self, key: K, cancel: CancelPolicy, data: C) -> Acquired<K, T, C> {
        let mut calls = lock_async(&self.state);
        if let Some(waiter) = self.try_join(&calls, &key, cancel) {
            return Acquired::Joined(waiter);
        }
        let (tx, rx) = watch::channel(None);
        let context = Arc::new(FlightContext {
            data,
            control: Mutex::new(FlightControl {
                waiters: 1,
                abort_when_abandoned: cancel == CancelPolicy::AbortWhenAbandoned,
                aborted: false,
                abort: None,
            }),
        });
        calls.insert(
            key.clone(),
            Call {
                rx: rx.clone(),
                context: Arc::clone(&context),
            },
        );
        let guard = TaskGuard {
            state: Arc::clone(&self.state),
            key: key.clone(),
            tx,
            context: Arc::clone(&context),
            completed: false,
        };
        let waiter = Waiter {
            state: Arc::clone(&self.state),
            key,
            rx,
            context,
            coalesced: false,
            done: false,
        };
        Acquired::Started(waiter, guard)
    }

    fn try_join(
        &self,
        calls: &Calls<K, T, C>,
        key: &K,
        cancel: CancelPolicy,
    ) -> Option<Waiter<K, T, C>> {
        let call = calls.get(key)?;
        let mut control = lock_async(&call.context.control);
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
            rx: call.rx.clone(),
            context: Arc::clone(&call.context),
            coalesced: true,
            done: false,
        })
    }
}

fn attach_abort(control: &Mutex<FlightControl>, abort: AbortHandle) {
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

fn remove_if_same<K: Eq + Hash, T, C>(
    state: &Registry<K, T, C>,
    key: &K,
    context: &Arc<FlightContext<C>>,
) {
    let mut calls = lock_async(state);
    if calls
        .get(key)
        .is_some_and(|call| Arc::ptr_eq(&call.context, context))
    {
        calls.remove(key);
    }
}
