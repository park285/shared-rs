use std::time::Duration;

use bytes::Bytes;

use super::state::Stamp;
use crate::mutex::lock;
use crate::record::{Capture, Entry, Header, JsonMerger, encode_unsigned};
use crate::sync::Mutex;
use crate::sync::atomic::{AtomicU64, Ordering};
use crate::sync::mpsc::Receiver;

pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub stdout_dropped: u64,
    pub stdout_truncated: u64,
    pub file_write_failed: u64,
    pub file_dropped: u64,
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

#[derive(Debug)]
pub struct Stopped(Mutex<Receiver<()>>);

impl Stopped {
    #[cfg(not(all(test, shuttle)))]
    pub const fn from_receiver(receiver: Receiver<()>) -> Self {
        Self(Mutex::new(receiver))
    }

    #[cfg(all(test, shuttle))]
    pub fn from_receiver(receiver: Receiver<()>) -> Self {
        Self(Mutex::new(receiver))
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        lock(&self.0).recv_timeout(timeout).is_ok()
    }
}

pub fn summary_line(stamp: &Stamp, msg: &str, dropped: u64, truncated: u64) -> Bytes {
    let time = stamp.text();
    let (d_val, d_slot) = encode_unsigned("dropped", u128::from(dropped), stamp.policy);
    let (t_val, t_slot) = encode_unsigned("truncated", u128::from(truncated), stamp.policy);
    let entries = [
        Entry {
            name: "dropped",
            value: d_val,
            capture: d_slot,
        },
        Entry {
            name: "truncated",
            value: t_val,
            capture: t_slot,
        },
    ];
    let mut merger = JsonMerger::new(stamp.policy, Capture::default());
    merger.insert_entries(entries);
    let (obj, _) = merger.finish();
    let header = Header {
        time: &time,
        level: "WARN",
        source: None,
        target: None,
        msg,
    };
    header.line(&obj)
}
