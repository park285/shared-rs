use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
#[cfg(all(test, not(shuttle)))]
use std::sync::{OnceLock, mpsc};

use crate::flight::outcome::{FlightError, FlightOutcome};
use crate::sync::{Arc, Condvar, Mutex, PoisonError, lock, try_lock};

type SlotState<T> = Mutex<Option<Result<T, FlightError>>>;
type Calls<K, T> = HashMap<K, Arc<SyncSlot<T>>>;

struct SyncSlot<T> {
    state: SlotState<T>,
    ready: Condvar,
    #[cfg(all(test, not(shuttle)))]
    waiting: OnceLock<mpsc::Sender<()>>,
}

impl<T: Clone> SyncSlot<T> {
    fn complete(&self, outcome: Result<T, FlightError>) {
        let mut state = lock(&self.state);
        if state.is_none() {
            *state = Some(outcome);
            self.ready.notify_all();
        }
    }

    fn wait(&self) -> Result<T, FlightError> {
        let mut state = lock(&self.state);
        #[cfg(all(test, not(shuttle)))]
        if let Some(waiting) = self.waiting.get() {
            waiting.send(()).expect("waiter observer");
        }
        while state.is_none() {
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.clone().unwrap_or(Err(FlightError::Abandoned))
    }
}

pub struct SyncFlight<K, T> {
    calls: Mutex<Calls<K, T>>,
}

impl<K, T> fmt::Debug for SyncFlight<K, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("SyncFlight");
        match try_lock(&self.calls) {
            Some(calls) => debug.field("inflight", &calls.len()),
            None => debug.field("inflight", &"<locked>"),
        };
        debug.finish()
    }
}

impl<K: Clone + Eq + Hash, T: Clone> Default for SyncFlight<K, T> {
    fn default() -> Self {
        Self::new()
    }
}

struct LeaderGuard<'a, K: Eq + Hash, T: Clone> {
    flight: &'a SyncFlight<K, T>,
    key: K,
    slot: Arc<SyncSlot<T>>,
    completed: bool,
}

impl<K: Eq + Hash, T: Clone> LeaderGuard<'_, K, T> {
    fn complete(mut self, value: T) -> T {
        self.flight.remove_if_same(&self.key, &self.slot);
        let shared = value.clone();
        self.slot.complete(Ok(shared));
        self.completed = true;
        value
    }
}

impl<K: Eq + Hash, T: Clone> Drop for LeaderGuard<'_, K, T> {
    fn drop(&mut self) {
        if !self.completed {
            self.flight.remove_if_same(&self.key, &self.slot);
            self.slot.complete(Err(FlightError::Panicked));
        }
    }
}

enum Ticket<T> {
    Leader(Arc<SyncSlot<T>>),
    Follower(Arc<SyncSlot<T>>),
}

impl<K: Clone + Eq + Hash, T: Clone> SyncFlight<K, T> {
    pub fn new() -> Self {
        Self {
            calls: Mutex::new(HashMap::new()),
        }
    }

    pub fn run(&self, key: K, init: impl FnOnce() -> T) -> Result<FlightOutcome<T>, FlightError> {
        match self.acquire(&key) {
            Ticket::Follower(slot) => Ok(FlightOutcome {
                value: slot.wait()?,
                coalesced: true,
            }),
            Ticket::Leader(slot) => {
                let guard = LeaderGuard {
                    flight: self,
                    key,
                    slot,
                    completed: false,
                };
                let value = guard.complete(init());
                Ok(FlightOutcome {
                    value,
                    coalesced: false,
                })
            }
        }
    }

    pub fn retain(&self, mut keep: impl FnMut(&K) -> bool) {
        lock(&self.calls).retain(|key, _| keep(key));
    }

    pub fn len(&self) -> usize {
        lock(&self.calls).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(all(test, not(shuttle)))]
    pub(super) fn observe_waiters(&self, key: &K) -> mpsc::Receiver<()> {
        let (sender, receiver) = mpsc::channel();
        let calls = lock(&self.calls);
        let slot = calls.get(key).expect("active leader");
        slot.waiting.set(sender).expect("single observer");
        receiver
    }

    fn acquire(&self, key: &K) -> Ticket<T> {
        let mut calls = lock(&self.calls);
        if let Some(slot) = calls.get(key) {
            return Ticket::Follower(Arc::clone(slot));
        }
        let slot = Arc::new(SyncSlot {
            state: Mutex::new(None),
            ready: Condvar::new(),
            #[cfg(all(test, not(shuttle)))]
            waiting: OnceLock::new(),
        });
        calls.insert(key.clone(), Arc::clone(&slot));
        Ticket::Leader(slot)
    }
}

impl<K: Eq + Hash, T> SyncFlight<K, T> {
    fn remove_if_same(&self, key: &K, slot: &Arc<SyncSlot<T>>) {
        let mut calls = lock(&self.calls);
        if calls
            .get(key)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
        {
            calls.remove(key);
        }
    }
}
