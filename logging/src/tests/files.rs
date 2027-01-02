use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use flate2::read::GzDecoder;

use super::super::file::{FILE_QUEUE_DEPTH, FileLane, FileQueue};
use super::super::lanes::Counters;
use super::super::maintenance::Trigger;
use super::super::perm;
use super::{Sink, clock, config, start};

fn file_lane(path: &Path, max_bytes: u64) -> (FileLane, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    let lane = FileLane::new(
        path.to_owned(),
        max_bytes,
        Arc::new(Trigger::default()),
        Arc::clone(&counters),
        Arc::new(clock as fn() -> SystemTime),
    );
    (lane, counters)
}

fn lane(dir: &Path, max_bytes: u64) -> (FileLane, Arc<Counters>, PathBuf) {
    let path = dir.join("bot.log");
    perm::ensure_file(&path).expect("log file");
    let (lane, counters) = file_lane(&path, max_bytes);
    (lane, counters, path)
}

fn stalled_queue(path: &Path) -> (FileQueue, Arc<Counters>) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let (lane, counters) = file_lane(path, 1 << 20);
    (FileQueue::start(lane).expect("file writer"), counters)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect();
    names.sort();
    names
}

fn line(byte: u8, length: usize) -> Vec<u8> {
    let mut line = vec![byte; length - 1];
    line.push(b'\n');
    line
}

#[test]
fn external_truncate_keeps_appending_at_the_new_end_without_rotating() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut lane, counters, path) = lane(dir.path(), 1000);
    lane.write(&line(b'a', 900));
    OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open")
        .set_len(0)
        .expect("truncate");
    lane.write(&line(b'b', 200));
    assert_eq!(fs::read(&path).expect("read"), line(b'b', 200));
    assert_eq!(names(dir.path()), ["bot.log"]);
    lane.write(&line(b'c', 700));
    lane.write(&line(b'd', 200));
    assert_eq!(
        names(dir.path()),
        ["bot-2023-11-14T22-13-20.000.log", "bot.log"]
    );
    assert_eq!(fs::read(&path).expect("read"), line(b'd', 200));
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
}

#[test]
fn a_removed_log_dir_is_recreated_on_the_next_rotation() {
    let root = tempfile::tempdir().expect("tempdir");
    let logs = root.path().join("logs");
    perm::ensure_dir(&logs).expect("log dir");
    let (mut lane, counters, path) = lane(&logs, 100);
    lane.write(&line(b'a', 80));
    fs::remove_dir_all(&logs).expect("remove");
    lane.write(&line(b'b', 80));
    assert_eq!(fs::read(&path).expect("read"), line(b'b', 80));
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
    let mode = |path: &Path| fs::metadata(path).expect("meta").permissions().mode() & 0o7777;
    assert_eq!(mode(&logs), 0o750);
    assert_eq!(mode(&path), 0o640);
}

#[test]
fn same_millisecond_rotations_get_distinct_backup_names() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut lane, _, path) = lane(dir.path(), 100);
    for byte in *b"abc" {
        lane.write(&line(byte, 80));
    }
    assert_eq!(
        names(dir.path()),
        [
            "bot-2023-11-14T22-13-20.000.log",
            "bot-2023-11-14T22-13-20.001.log",
            "bot.log"
        ]
    );
    let first = dir.path().join("bot-2023-11-14T22-13-20.000.log");
    assert_eq!(fs::read(first).expect("read"), line(b'a', 80));
    assert_eq!(fs::read(&path).expect("read"), line(b'c', 80));
    let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o7777;
    assert_eq!(mode, 0o640);
}

#[test]
fn lines_larger_than_the_file_limit_fail_and_are_counted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut lane, counters, path) = lane(dir.path(), 100);
    lane.write(&line(b'x', 150));
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 1);
    assert_eq!(fs::metadata(path).expect("meta").len(), 0);
}

#[test]
fn an_existing_file_rotates_only_when_exceeding_max_bytes() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("bot.log"), line(b'o', 95)).expect("seed");
    let (mut lane, _, path) = lane(dir.path(), 100);
    lane.write(&line(b'n', 5));
    let mut expected = line(b'o', 95);
    expected.extend_from_slice(&line(b'n', 5));
    assert_eq!(fs::read(&path).expect("read exact"), expected);
    assert_eq!(names(dir.path()), ["bot.log"]);

    lane.write(&line(b'r', 1));
    assert_eq!(fs::read(&path).expect("read rotated"), line(b'r', 1));
    let backup = dir.path().join("bot-2023-11-14T22-13-20.000.log");
    assert_eq!(fs::read(backup).expect("read backup"), expected);
}

#[test]
fn rotation_through_the_logger_compresses_into_the_archive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut small = config(dir.path());
    small.max_size_mb = 1;
    let (subscriber, guard) = start(&small, &Sink::default());
    let pad = "p".repeat(1000);
    tracing::subscriber::with_default(subscriber, || {
        for index in 0..1100 {
            tracing::info!(index, pad = pad.as_str(), "fill");
        }
    });
    drop(guard);
    assert_eq!(names(dir.path()), ["archive", "bot.log"]);
    let archive = dir.path().join("archive");
    assert_eq!(names(&archive), ["bot-2023-11-14T22-13-20.000.log.gz"]);
    let packed = archive.join("bot-2023-11-14T22-13-20.000.log.gz");
    assert_eq!(
        fs::metadata(&packed).expect("meta").permissions().mode() & 0o7777,
        0o640
    );
    assert_eq!(
        fs::metadata(&archive).expect("meta").permissions().mode() & 0o7777,
        0o750
    );
    let mut text = String::new();
    GzDecoder::new(fs::File::open(packed).expect("open"))
        .read_to_string(&mut text)
        .expect("gzip");
    assert!(text.starts_with("{\"time\":\"2023-11-14T22:13:20Z\",\"level\":\"INFO\",\"source\""));
    assert!(text.len() <= 1 << 20);
}

#[test]
fn a_stalled_file_writer_does_not_stall_the_logging_thread() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bot.log");
    let (queue, counters) = stalled_queue(&path);
    let (finished, done) = mpsc::channel();
    let logging = std::thread::spawn(move || {
        for _ in 0..FILE_QUEUE_DEPTH {
            queue.send(Bytes::from(line(b'q', 10)));
        }
        finished.send(()).ok();
        queue
    });
    let returned = done.recv_timeout(Duration::from_secs(1)).is_ok();
    let reader = fs::File::open(&path).expect("unblock the stalled open");
    let queue = logging.join().expect("logging thread");
    queue.close();
    drop(reader);
    assert!(
        returned,
        "the logging thread waited for the stalled file writer"
    );
    let written = fs::read(&path).expect("read");
    assert_eq!(written.len(), FILE_QUEUE_DEPTH * 10);
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
}

#[test]
fn full_file_queue_drops_excess_lines_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bot.log");
    let (queue, counters) = stalled_queue(&path);
    let total = FILE_QUEUE_DEPTH + 40;
    let (finished, done) = mpsc::channel();
    let logging = std::thread::spawn(move || {
        for _ in 0..total {
            queue.send(Bytes::from(line(b'd', 10)));
        }
        finished.send(()).ok();
        queue
    });
    let returned = done.recv_timeout(Duration::from_secs(1)).is_ok();
    let reader = fs::File::open(&path).expect("unblock stalled fifo");
    let queue = logging.join().expect("logging thread");
    queue.close();
    drop(reader);
    assert!(returned, "file queue send blocked when full");
    let dropped = counters.snapshot().file_dropped;
    assert!((39..=40).contains(&dropped), "dropped {dropped}");
}

#[test]
fn a_write_that_cannot_open_the_file_is_counted_and_the_next_write_recovers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let logs = dir.path().join("logs");
    fs::create_dir(&logs).expect("logs");
    let (mut lane, counters, path) = lane(&logs, 1 << 20);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).expect("read-only file");
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o500)).expect("read-only dir");
    lane.write(&line(b'a', 10));
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o700)).expect("writable dir");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("writable file");
    lane.write(&line(b'b', 10));
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 1);
    assert_eq!(fs::read(&path).expect("read"), line(b'b', 10));
}

#[test]
fn a_file_without_write_permission_is_moved_aside_and_logging_continues() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut lane, counters, path) = lane(dir.path(), 1 << 20);
    fs::write(&path, b"old\n").expect("old line");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).expect("read-only file");
    lane.write(&line(b'a', 10));
    assert_eq!(counters.file_write_failed.load(Ordering::Relaxed), 0);
    assert_eq!(fs::read(&path).expect("read"), line(b'a', 10));
    let moved: Vec<_> = fs::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").path())
        .filter(|entry| *entry != path)
        .collect();
    assert_eq!(moved.len(), 1);
    assert_eq!(fs::read(&moved[0]).expect("moved"), b"old\n");
}
