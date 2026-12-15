use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
#[cfg(all(test, not(shuttle)))]
use std::sync::{OnceLock, mpsc};

use crate::flight::{FlightError, FlightOutcome};
use crate::sync::{Arc, Condvar, Mutex, PoisonError, lock, try_lock};

type SlotState<T> = Mutex<Option<Result<T, FlightError>>>;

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

struct SyncEntry<T> {
    id: u64,
    slot: Arc<SyncSlot<T>>,
}

struct SyncState<K, T> {
    next_id: u64,
    calls: HashMap<K, SyncEntry<T>>,
}

pub struct SyncFlight<K, T> {
    state: Mutex<SyncState<K, T>>,
}

impl<K, T> fmt::Debug for SyncFlight<K, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("SyncFlight");
        match try_lock(&self.state) {
            Some(state) => debug.field("inflight", &state.calls.len()),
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
    id: u64,
    slot: Arc<SyncSlot<T>>,
    completed: bool,
}

impl<K: Eq + Hash, T: Clone> LeaderGuard<'_, K, T> {
    fn complete(mut self, value: T) -> T {
        self.flight.remove_if_same(&self.key, self.id);
        let shared = value.clone();
        self.slot.complete(Ok(shared));
        self.completed = true;
        value
    }
}

impl<K: Eq + Hash, T: Clone> Drop for LeaderGuard<'_, K, T> {
    fn drop(&mut self) {
        if !self.completed {
            self.flight.remove_if_same(&self.key, self.id);
            self.slot.complete(Err(FlightError::Panicked));
        }
    }
}

enum Ticket<T> {
    Leader(u64, Arc<SyncSlot<T>>),
    Follower(Arc<SyncSlot<T>>),
}

impl<K: Clone + Eq + Hash, T: Clone> SyncFlight<K, T> {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SyncState {
                next_id: 0,
                calls: HashMap::new(),
            }),
        }
    }

    pub fn run(&self, key: K, init: impl FnOnce() -> T) -> Result<FlightOutcome<T>, FlightError> {
        match self.acquire(&key) {
            Ticket::Follower(slot) => Ok(FlightOutcome {
                value: slot.wait()?,
                coalesced: true,
            }),
            Ticket::Leader(id, slot) => {
                let guard = LeaderGuard {
                    flight: self,
                    key,
                    id,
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
        lock(&self.state).calls.retain(|key, _| keep(key));
    }

    pub fn len(&self) -> usize {
        lock(&self.state).calls.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(all(test, not(shuttle)))]
    pub(super) fn observe_waiters(&self, key: &K) -> mpsc::Receiver<()> {
        let (sender, receiver) = mpsc::channel();
        let state = lock(&self.state);
        let entry = state.calls.get(key).expect("active leader");
        entry.slot.waiting.set(sender).expect("single observer");
        receiver
    }

    fn acquire(&self, key: &K) -> Ticket<T> {
        let mut state = lock(&self.state);
        if let Some(entry) = state.calls.get(key) {
            return Ticket::Follower(Arc::clone(&entry.slot));
        }
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let slot = Arc::new(SyncSlot {
            state: Mutex::new(None),
            ready: Condvar::new(),
            #[cfg(all(test, not(shuttle)))]
            waiting: OnceLock::new(),
        });
        state.calls.insert(
            key.clone(),
            SyncEntry {
                id,
                slot: Arc::clone(&slot),
            },
        );
        Ticket::Leader(id, slot)
    }
}

impl<K: Eq + Hash, T> SyncFlight<K, T> {
    fn remove_if_same(&self, key: &K, id: u64) {
        let mut state = lock(&self.state);
        if state.calls.get(key).is_some_and(|entry| entry.id == id) {
            state.calls.remove(key);
        }
    }
}
