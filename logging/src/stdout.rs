use std::io::{self, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::json::{self, Dialect};
use super::record::Capture;
use super::{Counters, Stamp, lock, summary_line};

pub const QUEUE_DEPTH: usize = 256;
pub const MAX_LINE_BYTES: usize = 64 << 10;
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const LOST_LINES: &str = "async stdout writer lost lines";

pub struct Queued {
    pub bytes: Vec<u8>,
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
    pub fn bounded(bytes: Vec<u8>, capture: impl FnOnce() -> Capture) -> Self {
        if bytes.len() <= MAX_LINE_BYTES {
            return Self {
                bytes,
                truncated: false,
            };
        }
        Self {
            bytes: truncated_line(bytes.len(), &capture()),
            truncated: true,
        }
    }
}

pub fn truncated_line(original_bytes: usize, capture: &Capture) -> Vec<u8> {
    let mut out = format!("{{\"stdout_truncated\":true,\"stdout_original_bytes\":{original_bytes}")
        .into_bytes();
    for (key, value) in capture.texts() {
        out.extend_from_slice(b",\"");
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(b"\":");
        json::string(&mut out, value, Dialect::Stdout);
    }
    out.extend_from_slice(b"}\n");
    out
}

#[derive(Debug)]
pub struct StdoutLane {
    sender: Mutex<Option<SyncSender<Queued>>>,
    counters: Arc<Counters>,
}

#[derive(Debug)]
pub struct Stopped(Receiver<()>);

impl Stopped {
    pub fn wait(&self, timeout: Duration) -> bool {
        self.0.recv_timeout(timeout).is_ok()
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
        let writer = Writer {
            target,
            counters: Arc::clone(&counters),
            stamp,
        };
        thread::Builder::new()
            .name("log-stdout".to_owned())
            .spawn(move || writer.run(&receiver, &stopped))?;
        let lane = Self {
            sender: Mutex::new(Some(sender)),
            counters,
        };
        Ok((lane, Stopped(waiter)))
    }

    pub fn send(&self, line: Queued) {
        let sender = lock(&self.sender);
        let refused = sender.as_ref().is_none_or(|sender| {
            matches!(
                sender.try_send(line),
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_))
            )
        });
        drop(sender);
        if refused {
            self.counters.stdout_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn close(&self) {
        drop(lock(&self.sender).take());
    }
}

struct Writer {
    target: Box<dyn Write + Send>,
    counters: Arc<Counters>,
    stamp: Stamp,
}

impl Writer {
    fn run(mut self, receiver: &Receiver<Queued>, stopped: &SyncSender<()>) {
        for line in receiver {
            self.forward(&line);
        }
        self.write_summary();
        stopped.send(()).ok();
    }

    fn forward(&mut self, line: &Queued) {
        let written = self
            .target
            .write_all(&line.bytes)
            .and_then(|()| self.target.flush());
        if written.is_err() {
            self.counters.stdout_dropped.fetch_add(1, Ordering::Relaxed);
        } else if line.truncated {
            self.counters
                .stdout_truncated
                .fetch_add(1, Ordering::Relaxed);
        }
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
