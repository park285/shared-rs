#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::time::millis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutorSnapshot {
    pub running_workers: u64,
    pub in_flight: u64,
    pub oldest_in_flight_age_ms: u64,
}

#[derive(Debug, Default)]
pub struct ExecutorTracker {
    running: AtomicU64,
    next: AtomicU64,
    started: Mutex<HashMap<u64, Instant>>,
}

#[must_use = "dropping the guard stops counting these workers"]
#[derive(Debug)]
pub struct WorkerGuard<'a> {
    tracker: &'a ExecutorTracker,
    count: u64,
}

#[must_use = "dropping the guard ends the attempt"]
#[derive(Debug)]
pub struct AttemptGuard<'a> {
    tracker: &'a ExecutorTracker,
    id: u64,
}

impl ExecutorTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start_workers(&self, count: u64) -> WorkerGuard<'_> {
        self.running.fetch_add(count, Ordering::Relaxed);
        WorkerGuard {
            tracker: self,
            count,
        }
    }

    pub fn begin_attempt(&self, now: Instant) -> AttemptGuard<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, now);
        AttemptGuard { tracker: self, id }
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

impl Drop for WorkerGuard<'_> {
    fn drop(&mut self) {
        self.tracker
            .running
            .fetch_sub(self.count, Ordering::Relaxed);
    }
}

impl Drop for AttemptGuard<'_> {
    fn drop(&mut self) {
        self.tracker
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}
