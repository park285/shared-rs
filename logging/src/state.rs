use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use time::UtcOffset;

use super::{Policy, Stats, json};

#[derive(Debug, Default)]
pub struct Counters {
    pub stdout_dropped: AtomicU64,
    pub stdout_truncated: AtomicU64,
    pub file_write_failed: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> Stats {
        Stats {
            stdout_dropped: self.stdout_dropped.load(Ordering::Relaxed),
            stdout_truncated: self.stdout_truncated.load(Ordering::Relaxed),
            file_write_failed: self.file_write_failed.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub clock: fn() -> SystemTime,
    pub offset: UtcOffset,
    pub policy: Policy,
}

impl Stamp {
    pub fn text(&self) -> String {
        json::timestamp((self.clock)(), self.offset)
    }
}
