use std::path::Path;
use std::sync::Arc;
#[cfg(not(shuttle))]
use std::sync::atomic::Ordering;
#[cfg(not(shuttle))]
use std::thread;
use std::time::SystemTime;
#[cfg(not(shuttle))]
use std::time::{Duration, Instant};
#[cfg(not(shuttle))]
use std::{fs, io};

#[cfg(not(shuttle))]
use bytes::Bytes;

#[cfg(not(shuttle))]
use super::super::lanes::CLOSE_TIMEOUT;
use super::{Counters, FileLane, FileQueue, Trigger};
#[cfg(not(shuttle))]
use super::{lock, open_append, share_writable};

const fn clock() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

fn start_queue(path: &Path) -> (FileQueue, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    let lane = FileLane::new(
        path.to_owned(),
        1 << 20,
        Arc::new(Trigger::default()),
        Arc::clone(&counters),
        Arc::new(clock as fn() -> SystemTime),
    );
    (FileQueue::start(lane).expect("file writer"), counters)
}

#[cfg(not(shuttle))]
fn make_fifo(path: &Path) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo");
    assert!(made.success());
}

#[cfg(not(shuttle))]
#[test]
fn lines_sent_while_closing_are_counted_as_dropped_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bot.log");
    make_fifo(&path);
    let (queue, counters) = start_queue(&path);
    let queue = Arc::new(queue);
    for index in 0..64 {
        queue.send(Bytes::from(format!("queued {index}\n")));
    }
    let closing = thread::spawn({
        let queue = Arc::clone(&queue);
        move || queue.close()
    });
    while lock(&queue.ledger).sender.is_some() {
        thread::yield_now();
    }
    let started = Instant::now();
    queue.send(Bytes::from_static(b"late\n"));
    assert!(started.elapsed() < Duration::from_millis(100));
    assert_eq!(counters.file_dropped.load(Ordering::Relaxed), 1);
    let reader = fs::File::open(&path).expect("unblock the stalled open");
    closing.join().expect("close");
    drop(reader);
    queue.send(Bytes::from_static(b"after-close\n"));
    assert_eq!(counters.file_dropped.load(Ordering::Relaxed), 2);
    let written = fs::read_to_string(&path).expect("log file");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 64, "{written}");
    assert_eq!(lines.last(), Some(&"queued 63"), "{written}");
}

#[cfg(not(shuttle))]
#[test]
fn close_waits_at_most_close_timeout_for_a_stalled_writer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bot.log");
    make_fifo(&path);
    let (queue, counters) = start_queue(&path);
    queue.send(Bytes::from_static(b"stalled\n"));
    let started = Instant::now();
    queue.close();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= CLOSE_TIMEOUT.saturating_sub(Duration::from_millis(150))
            && elapsed < CLOSE_TIMEOUT + Duration::from_secs(2),
        "{elapsed:?}"
    );
    assert!(counters.file_dropped.load(Ordering::Relaxed) >= 1);
    let _reader = fs::OpenOptions::new()
        .read(true)
        .open(&path)
        .expect("open fifo");
    drop(queue);
}

#[cfg(not(shuttle))]
#[test]
fn drop_closes_file_queue_without_explicit_close() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("dropped.log");
    let (queue, counters) = start_queue(&path);
    queue.send(Bytes::from_static(b"via-drop\n"));
    drop(queue);
    assert_eq!(counters.file_dropped.load(Ordering::Relaxed), 0);
    assert_eq!(fs::read_to_string(&path).expect("log file"), "via-drop\n");
}

#[cfg(not(shuttle))]
#[test]
fn abandon_stops_worker_loop_without_double_counting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("abandoned.log");
    make_fifo(&fifo);
    let (stalled, counters) = start_queue(&fifo);
    stalled.send(Bytes::from_static(b"first\n"));
    stalled.send(Bytes::from_static(b"second\n"));
    stalled.close();
    let dropped_after_abandon = counters.file_dropped.load(Ordering::Relaxed);
    assert!(dropped_after_abandon >= 1);
    let _reader = fs::OpenOptions::new()
        .read(true)
        .open(&fifo)
        .expect("open fifo");
    assert!(
        stalled.stopped.wait(CLOSE_TIMEOUT),
        "writer loop did not stop"
    );
    assert_eq!(
        counters.file_dropped.load(Ordering::Relaxed),
        dropped_after_abandon
    );
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
}

#[cfg(shuttle)]
mod shuttle_tests {
    use std::fs;
    use std::sync::Arc;

    use bytes::Bytes;
    use shuttle::sync::atomic::Ordering;
    use shuttle::thread;

    use super::start_queue;

    fn run_iteration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bot.log");
        let (queue, counters) = start_queue(&path);
        let queue = Arc::new(queue);
        let p1 = thread::spawn({
            let queue = Arc::clone(&queue);
            move || {
                for i in 0..4 {
                    queue.send(Bytes::from(format!("p1-{i}\n")));
                }
            }
        });
        let p2 = thread::spawn({
            let queue = Arc::clone(&queue);
            move || {
                for i in 0..4 {
                    queue.send(Bytes::from(format!("p2-{i}\n")));
                }
            }
        });
        let closer = thread::spawn({
            let queue = Arc::clone(&queue);
            move || queue.close()
        });
        p1.join().expect("p1");
        p2.join().expect("p2");
        closer.join().expect("closer");
        queue.close();
        let written = fs::read_to_string(&path).unwrap_or_default();
        let written_lines = u64::try_from(written.lines().count()).expect("line count fits u64");
        let dropped = counters.file_dropped.load(Ordering::Relaxed);
        assert_eq!(written_lines + dropped, 8);
        assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn shuttle_file_queue_concurrent_send_and_close_preserve_accounting() {
        shuttle::check_random(run_iteration, 200);
    }

    #[test]
    fn shuttle_file_queue_drop_without_close_terminates_cleanly() {
        shuttle::check_random(
            || {
                let dir = tempfile::tempdir().expect("tempdir");
                let path = dir.path().join("drop.log");
                let (queue, counters) = start_queue(&path);
                queue.send(Bytes::from_static(b"line-1\n"));
                drop(queue);
                let written = fs::read_to_string(&path).unwrap_or_default();
                let written_lines =
                    u64::try_from(written.lines().count()).expect("line count fits u64");
                assert_eq!(
                    written_lines + counters.file_dropped.load(Ordering::Relaxed),
                    1
                );
            },
            100,
        );
    }
}

#[cfg(not(shuttle))]
#[test]
fn a_log_is_moved_only_while_locked_or_when_it_cannot_be_written() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("app.log");
    fs::write(&path, b"old\n").expect("log");
    let observed = fs::symlink_metadata(&path).expect("metadata");

    let shared = share_writable(open_append(&path, &observed)).expect("lock");
    let rollup = fs::File::open(&path).expect("rollup");
    assert!(shared.is_some() && rollup.try_lock().is_err());
    drop(shared);
    rollup.try_lock().expect("released");

    let denied = Err(io::ErrorKind::PermissionDenied.into());
    assert!(share_writable(denied).expect("unwritable").is_none());
    let exhausted = io::Error::from_raw_os_error(rustix::io::Errno::MFILE.raw_os_error());
    let refused = share_writable(Err(exhausted)).expect_err("descriptor limit");
    assert_eq!(
        refused.raw_os_error(),
        Some(rustix::io::Errno::MFILE.raw_os_error())
    );
}
