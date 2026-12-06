use std::fs;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime};

use bytes::Bytes;

use super::super::maintenance::Trigger;
use super::super::{Counters, lock};
use super::{FileLane, FileQueue, Settings};

const fn clock() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

#[test]
fn lines_sent_while_closing_land_after_the_queued_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bot.log");
    let queue = Arc::new(
        FileQueue::start(FileLane::new(Settings {
            path: path.clone(),
            max_bytes: 1 << 20,
            trigger: Arc::new(Trigger::default()),
            counters: Arc::new(Counters::default()),
            clock: Arc::new(clock as fn() -> SystemTime),
        }))
        .expect("file writer"),
    );
    let stalled = lock(&queue.lane.active);
    for index in 0..64 {
        queue.send(Bytes::from(format!("queued {index}\n")));
    }
    let closing = thread::spawn({
        let queue = Arc::clone(&queue);
        move || queue.close()
    });
    while lock(&queue.sender).is_some() {
        thread::yield_now();
    }
    let late = thread::spawn({
        let queue = Arc::clone(&queue);
        move || queue.send(Bytes::from_static(b"late\n"))
    });
    thread::sleep(Duration::from_millis(50));
    drop(stalled);
    let stalled = lock(&queue.lane.active);
    thread::sleep(Duration::from_millis(50));
    drop(stalled);
    late.join().expect("late sender");
    closing.join().expect("close");
    let written = fs::read_to_string(&path).expect("log file");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 65, "{written}");
    assert_eq!(lines.last(), Some(&"late"), "{written}");
}
