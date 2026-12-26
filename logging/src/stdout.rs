use std::io::{self, Write};
use std::mem;
use std::sync::Arc;

use crate::sync::atomic::Ordering;
use crate::sync::mpsc::{self, Receiver, SyncSender};
use crate::sync::{Mutex, thread};
use std::time::Duration;

use bytes::Bytes;

use super::json;
use super::record::Capture;
use super::{Counters, Stamp, lock, summary_line};

pub const QUEUE_DEPTH: usize = 256;
pub const MAX_LINE_BYTES: usize = 64 << 10;
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const LOST_LINES: &str = "async stdout writer lost lines";

pub struct Queued {
    pub bytes: Bytes,
    pub truncated: bool,
}

impl std::fmt::Debug for Queued {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Queued")
            .field("bytes", &self.bytes.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

impl Queued {
    pub fn bounded(bytes: Bytes, capture: &Capture) -> Self {
        if bytes.len() <= MAX_LINE_BYTES {
            return Self {
                bytes,
                truncated: false,
            };
        }
        Self {
            bytes: truncated_line(bytes.len(), capture),
            truncated: true,
        }
    }
}

pub fn truncated_line(original_bytes: usize, capture: &Capture) -> Bytes {
    let mut out = format!("{{\"stdout_truncated\":true,\"stdout_original_bytes\":{original_bytes}")
        .into_bytes();
    for (key, value) in capture.texts() {
        out.extend_from_slice(b",\"");
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(b"\":");
        json::string(&mut out, value);
    }
    out.extend_from_slice(b"}\n");
    Bytes::from(out)
}

#[derive(Debug)]
struct Ledger {
    sender: Option<SyncSender<Queued>>,
    unsettled: u64,
    abandoned: bool,
}

#[derive(Debug)]
pub struct StdoutLane {
    ledger: Arc<Mutex<Ledger>>,
    counters: Arc<Counters>,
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

impl StdoutLane {
    pub fn start(
        target: Box<dyn Write + Send>,
        counters: Arc<Counters>,
        stamp: Stamp,
    ) -> io::Result<(Self, Stopped)> {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_DEPTH);
        let (stopped, waiter) = mpsc::sync_channel(1);
        let ledger = Arc::new(Mutex::new(Ledger {
            sender: Some(sender),
            unsettled: 0,
            abandoned: false,
        }));
        let writer = Writer {
            target,
            ledger: Arc::clone(&ledger),
            counters: Arc::clone(&counters),
            stamp,
        };
        thread::Builder::new()
            .name("log-stdout".to_owned())
            .spawn(move || writer.run(&receiver, &stopped))?;
        let lane = Self { ledger, counters };
        Ok((lane, Stopped::from_receiver(waiter)))
    }

    pub fn send(&self, line: Queued) {
        let mut ledger = lock(&self.ledger);
        let accepted = ledger
            .sender
            .as_ref()
            .is_some_and(|sender| sender.try_send(line).is_ok());
        if accepted {
            ledger.unsettled += 1;
        }
        drop(ledger);
        if !accepted {
            self.counters.stdout_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn close(&self) {
        drop(lock(&self.ledger).sender.take());
    }

    pub fn abandon(&self) {
        let mut ledger = lock(&self.ledger);
        ledger.abandoned = true;
        let unsettled = mem::take(&mut ledger.unsettled);
        self.counters
            .stdout_dropped
            .fetch_add(unsettled, Ordering::Relaxed);
    }
}

impl Drop for StdoutLane {
    fn drop(&mut self) {
        self.close();
    }
}

struct Writer {
    target: Box<dyn Write + Send>,
    ledger: Arc<Mutex<Ledger>>,
    counters: Arc<Counters>,
    stamp: Stamp,
}

impl Writer {
    fn run(mut self, receiver: &Receiver<Queued>, stopped: &SyncSender<()>) {
        let mut pending_flush = 0_usize;
        let mut next = receiver.recv().ok();
        while let Some(line) = next.take() {
            let mut written = self.target.write_all(&line.bytes).is_ok();
            pending_flush += 1;
            if written && pending_flush < 64 {
                if let Ok(queued) = receiver.try_recv() {
                    next = Some(queued);
                } else {
                    written = self.target.flush().is_ok();
                    pending_flush = 0;
                }
            } else {
                if written {
                    written = self.target.flush().is_ok();
                }
                pending_flush = 0;
            }
            if !self.settle(&line, written) {
                return;
            }
            if next.is_none() {
                next = receiver.recv().ok();
            }
        }
        if pending_flush > 0 {
            let _ = self.target.flush();
        }
        self.write_summary();
        stopped.send(()).ok();
    }

    fn settle(&self, line: &Queued, written: bool) -> bool {
        let mut ledger = lock(&self.ledger);
        if ledger.abandoned {
            return false;
        }
        ledger.unsettled -= 1;
        if !written {
            self.counters.stdout_dropped.fetch_add(1, Ordering::Relaxed);
        } else if line.truncated {
            self.counters
                .stdout_truncated
                .fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn write_summary(&mut self) {
        let dropped = self.counters.stdout_dropped.load(Ordering::Relaxed);
        let truncated = self.counters.stdout_truncated.load(Ordering::Relaxed);
        if dropped == 0 && truncated == 0 {
            return;
        }
        let line = summary_line(&self.stamp, LOST_LINES, dropped, truncated);
        self.target.write_all(&line).ok();
        self.target.flush().ok();
    }
}
