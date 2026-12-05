#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use crate::millis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutorSnapshot {
    pub running_workers: u64,
    pub in_flight: u64,
    pub oldest_in_flight_age_ms: u64,
}

#[derive(Debug, Default)]
struct State {
    running: AtomicU64,
    next: AtomicU64,
    started: Mutex<HashMap<u64, Instant>>,
}

#[derive(Clone, Debug, Default)]
pub struct ExecutorTracker(Arc<State>);

#[must_use = "dropping the guard stops counting these workers"]
#[derive(Debug)]
pub struct Workers {
    tracker: ExecutorTracker,
    count: u64,
}

#[must_use = "dropping the guard ends the attempt"]
#[derive(Debug)]
pub struct Attempt {
    tracker: ExecutorTracker,
    id: u64,
}

impl ExecutorTracker {
    pub fn start_workers(&self, count: u64) -> Workers {
        self.0.running.fetch_add(count, Ordering::Relaxed);
        Workers {
            tracker: self.clone(),
            count,
        }
    }

    pub fn begin_attempt(&self, now: Instant) -> Attempt {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        self.0
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, now);
        Attempt {
            tracker: self.clone(),
            id,
        }
    }

    pub fn snapshot(&self, now: Instant) -> ExecutorSnapshot {
        let started = self
            .0
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let oldest = started
            .values()
            .map(|&at| now.saturating_duration_since(at))
            .max()
            .unwrap_or_default();
        ExecutorSnapshot {
            running_workers: self.0.running.load(Ordering::Relaxed),
            in_flight: started.len() as u64,
            oldest_in_flight_age_ms: millis(oldest),
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.tracker
            .0
            .running
            .fetch_sub(self.count, Ordering::Relaxed);
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.tracker
            .0
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}
