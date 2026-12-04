#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::millis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutorSnapshot {
    pub running_workers: u64,
    pub in_flight: u64,
    pub oldest_in_flight_age_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AttemptId(u64);

#[derive(Debug, Default)]
pub struct ExecutorTracker {
    running: AtomicU64,
    next: AtomicU64,
    started: Mutex<HashMap<u64, Instant>>,
}

impl ExecutorTracker {
    pub fn start_workers(&self, count: u64) {
        self.running.fetch_add(count, Ordering::Relaxed);
    }

    pub fn stop_workers(&self, count: u64) -> bool {
        self.running
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |running| {
                running.checked_sub(count)
            })
            .is_ok()
    }

    pub fn begin_attempt(&self, now: Instant) -> AttemptId {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, now);
        AttemptId(id)
    }

    pub fn end_attempt(&self, id: AttemptId) -> bool {
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id.0)
            .is_some()
    }

    pub fn snapshot(&self, now: Instant) -> ExecutorSnapshot {
        let started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        let oldest = started
            .values()
            .map(|&at| now.saturating_duration_since(at))
            .max()
            .unwrap_or_default();
        ExecutorSnapshot {
            running_workers: self.running.load(Ordering::Relaxed),
            in_flight: started.len() as u64,
            oldest_in_flight_age_ms: millis(oldest),
        }
    }
}
