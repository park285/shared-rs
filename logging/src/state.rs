use std::fmt;
use std::sync::Arc;

use crate::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use jiff::tz::TimeZone;

use super::{Policy, Stats, json};

pub trait Clock: Send + Sync + fmt::Debug + 'static {
    fn now(&self) -> SystemTime;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

impl Clock for fn() -> SystemTime {
    fn now(&self) -> SystemTime {
        self()
    }
}

#[derive(Debug, Default)]
pub struct Counters {
    pub stdout_dropped: AtomicU64,
    pub stdout_truncated: AtomicU64,
    pub file_write_failed: AtomicU64,
    pub file_dropped: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> Stats {
        Stats {
            stdout_dropped: self.stdout_dropped.load(Ordering::Relaxed),
            stdout_truncated: self.stdout_truncated.load(Ordering::Relaxed),
            file_write_failed: self.file_write_failed.load(Ordering::Relaxed),
            file_dropped: self.file_dropped.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stamp {
    pub clock: Arc<dyn Clock>,
    pub zone: TimeZone,
    pub policy: Policy,
}

impl Stamp {
    pub fn text(&self) -> String {
        json::timestamp(self.clock.now(), &self.zone)
    }
}
