use crate::guard::lock;
use std::assert_matches;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use jiff::tz::TimeZone;

use super::super::perm::PermError;
use super::super::stdout::QUEUE_DEPTH;
use super::super::{Builder, Error, Stats};
use super::{Sink, clock, config, file_lines, start, without_source};

#[test]
fn startup_line_names_the_lanes_and_respects_the_level() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let (_subscriber, guard) = start(&config(dir.path()), &sink);
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let expected = format!(
        "{{\"time\":\"2023-11-14T22:13:20Z\",\"level\":\"INFO\",\"msg\":\"file_logging_enabled\",\"path\":\"{}\",\"archive_dir\":\"{}\",\"async_stdout\":true}}\n",
        path.display(),
        dir.path().join("archive").display()
    );
    assert_eq!(without_source(&file_lines(&path)[0]), expected);
    assert_eq!(sink.lines(), file_lines(&path));
    assert!(file_lines(&path)[0].contains("\"source\":\"src/builder.rs:"));
    let quiet = tempfile::tempdir().expect("tempdir");
    let mut warn = config(quiet.path());
    warn.level = crate::LogLevel::Warn;
    let (subscriber, guard) = start(&warn, &Sink::default());
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("hidden");
        tracing::warn!("shown");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let lines = file_lines(&path);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("\"level\":\"WARN\",\"source\""));
}

#[test]
fn rooted_file_names_stay_under_the_log_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut nested = config(dir.path());
    nested.file = "/./nested/../bot.log".to_owned();
    let (_subscriber, guard) = Builder::new(&nested)
        .stdout(Sink::default())
        .clock(clock as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
        .build()
        .expect("logger builds");
    assert_eq!(guard.path(), Some(dir.path().join("bot.log").as_path()));
}

#[test]
fn zero_rotation_limits_are_rejected_before_touching_the_disk() {
    let dir = tempfile::tempdir().expect("tempdir");
    for field in 0..3 {
        let mut invalid = config(dir.path());
        match field {
            0 => invalid.max_size_mb = 0,
            1 => invalid.max_backups = 0,
            _ => invalid.max_age_days = 0,
        }
        let built = Builder::new(&invalid)
            .stdout(Sink::default())
            .clock(clock as fn() -> SystemTime)
            .time_zone(TimeZone::UTC)
            .build();
        assert_matches!(built, Err(Error::InvalidConfig { .. }));
    }
    assert!(!dir.path().join("bot.log").exists());
}

#[test]
fn blank_file_names_name_the_log_dir_and_are_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut blank = config(dir.path());
    blank.file = String::new();
    let built = Builder::new(&blank)
        .stdout(Sink::default())
        .clock(clock as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
        .build();
    let Err(error) = built else {
        panic!("a blank file name must not build");
    };
    assert!(
        error
            .to_string()
            .starts_with("logging: enable file logging with stdout: prepare log file "),
        "{error}"
    );
    let cause = std::error::Error::source(&error).and_then(|source| source.downcast_ref());
    assert_matches!(cause, Some(PermError::Directory), "{cause:?}");
}

struct Exploding;

impl fmt::Debug for Exploding {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        panic!("masked values are never formatted")
    }
}

#[test]
fn fields_follow_spans_and_are_sanitized_by_kind() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    tracing::subscriber::with_default(subscriber, || {
        let outer =
            tracing::info_span!("outer", request_id = "r1", attempt = tracing::field::Empty);
        let _outer = outer.enter();
        let inner = tracing::debug_span!("inner", room = "secret room");
        let _inner = inner.enter();
        outer.record("attempt", 2);
        let bytes: &[u8] = b"raw";
        tracing::info!(password = ?Exploding, cfg = ?BTreeMap::from([("name", "n"), ("token", "t")]), data = bytes, "connect token=abc");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = without_source(&file_lines(&path)[1]);
    assert_eq!(
        &line[line.find("\"msg\"").expect("msg")..],
        "\"msg\":\"connect token=***REDACTED***\",\"request_id\":\"r1\",\"attempt\":2,\"room\":\"***REDACTED***\",\"password\":\"***REDACTED***\",\"cfg\":\"{\\\"name\\\": \\\"n\\\", \\\"token\\\": ***REDACTED***}\",\"data\":\"***BLOCKED:unsupported_type***\"}\n"
    );
}

#[test]
fn recording_a_span_field_again_replaces_its_value() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    tracing::subscriber::with_default(subscriber, || {
        let span = tracing::info_span!("job", attempt = tracing::field::Empty, request_id = "r1");
        let _entered = span.enter();
        for attempt in 1..=1000 {
            span.record("attempt", attempt);
        }
        span.record("request_id", "r2");
        tracing::info!("done");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = without_source(&file_lines(&path)[1]);
    assert_eq!(
        &line[line.find("\"msg\"").expect("msg")..],
        "\"msg\":\"done\",\"request_id\":\"r2\",\"attempt\":1000}\n"
    );
}

fn emit_rendered_secrets(owned: &str) {
    tracing::info!(key = ?"sk_x", "debug str");
    tracing::info!(key = ?owned, "debug string");
    tracing::info!(key = ?" API_KEY ", "debug exact");
    tracing::info!(key = ?Some("GHP_x"), "debug option");
    tracing::info!(key = %"\"xoxb-1\"", "display quoted");
}

fn emit_visible_values() {
    tracing::info!(key = ?"cache:user:1", "debug benign");
    tracing::info!(key = ?("sk", "x"), "debug split");
    tracing::info!(key = "\"sk_x\"", "plain quoted");
}

#[test]
fn rendered_values_under_the_broad_key_are_checked_inside_their_quotes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let owned = String::from("AAAAaaaa1111AAAAaaaa1111");
    tracing::subscriber::with_default(subscriber, || {
        emit_rendered_secrets(&owned);
        emit_visible_values();
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let shown: Vec<String> = file_lines(&path)[1..]
        .iter()
        .map(|line| line[line.find("\"key\":").expect("key")..].to_owned())
        .collect();
    let redacted = "\"key\":\"***REDACTED***\"}\n";
    assert_eq!(
        shown,
        [
            redacted,
            redacted,
            redacted,
            redacted,
            redacted,
            "\"key\":\"\\\"cache:user:1\\\"\"}\n",
            "\"key\":\"(\\\"sk\\\", \\\"x\\\")\"}\n",
            "\"key\":\"\\\"sk_x\\\"\"}\n",
        ]
    );
}

struct Request;

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("room", &"r1")
            .field("thread_id", &7)
            .field("key", &"k1")
            .field("name", &"n")
            .finish()
    }
}

#[test]
fn rendered_composites_mask_privacy_and_key_fields_inside_them() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let request = Request;
    let sessions = BTreeMap::from([("user_name", "s1")]);
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(req = ?request, map = ?sessions, shown = %"room=lobby x", plain = "room=lobby");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = file_lines(&path).swap_remove(1);
    assert!(
        line.ends_with(",\"req\":\"Request { room: ***REDACTED***, thread_id: ***REDACTED***, key: ***REDACTED***, name: \\\"n\\\" }\",\"map\":\"{\\\"user_name\\\": ***REDACTED***}\",\"shown\":\"room=***REDACTED*** x\",\"plain\":\"room=lobby\"}\n"),
        "{line}"
    );
}

#[derive(Debug)]
struct Failure(&'static str, Option<Box<Self>>);

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.1
            .as_deref()
            .map(|cause| cause as &(dyn std::error::Error + 'static))
    }
}

#[test]
fn errors_render_their_source_chain_and_are_redacted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let error = Failure(
        "request failed",
        Some(Box::new(Failure("dial https://u:x@h/ token=abc", None))),
    );
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!(error = &error as &(dyn std::error::Error + 'static), shown = %error);
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = file_lines(&path).swap_remove(1);
    assert!(line.ends_with(",\"msg\":\"\",\"error\":\"request failed: dial https://***REDACTED***@h/ token=***REDACTED***\",\"shown\":\"request failed\"}\n"), "{line}");
}

#[test]
fn error_fields_are_masked_like_formatted_fields() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let error = Failure(
        "lookup failed",
        Some(Box::new(Failure("room=lobby chat_id=7 key=abc", None))),
    );
    let rendered = "lookup failed: room=lobby chat_id=7 key=abc";
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!(error = &error as &(dyn std::error::Error + 'static), shown = %rendered);
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = file_lines(&path).swap_remove(1);
    let field = |name: &str| {
        let start = line.find(&format!("\"{name}\":\"")).expect(name) + name.len() + 4;
        let end = start + line[start..].find('"').expect("closing quote");
        line[start..end].to_owned()
    };
    assert_eq!(field("error"), field("shown"), "{line}");
    assert!(!field("error").contains("lobby"), "{line}");
}

struct Gate {
    open: Arc<Mutex<Receiver<()>>>,
    written: Sink,
}

impl Write for Gate {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        lock(&self.open).recv().ok();
        self.written.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn full_stdout_queue_drops_lines_and_reports_the_loss() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (open, gate) = mpsc::channel();
    let written = Sink::default();
    let target = Gate {
        open: Arc::new(Mutex::new(gate)),
        written: written.clone(),
    };
    let (subscriber, guard) = Builder::new(&config(dir.path()))
        .stdout(target)
        .clock(clock as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
        .build()
        .expect("logger builds");
    let sent = QUEUE_DEPTH + 40;
    tracing::subscriber::with_default(subscriber, || {
        for index in 0..sent {
            tracing::info!(index, "line");
        }
    });
    let dropped = guard.stats().stdout_dropped;
    assert!((39..=41).contains(&dropped), "dropped {dropped}");
    for _ in 0..=sent + 1 {
        open.send(()).ok();
    }
    let path = guard.path().expect("file lane").to_path_buf();
    let counters = guard.counters().expect("counters");
    drop(guard);
    let file_dropped = usize::try_from(counters.snapshot().file_dropped).expect("file dropped");
    let stdout = written.lines();
    assert_eq!(stdout.len() as u64, (sent + 1) as u64 - dropped + 1);
    let summary = format!(
        "\"msg\":\"async stdout writer lost lines\",\"dropped\":{dropped},\"truncated\":0}}\n"
    );
    assert!(stdout.last().expect("summary").ends_with(&summary));
    let file = file_lines(&path);
    assert_eq!(file.len() + file_dropped, sent + 2);
    if file_dropped == 0 {
        assert!(file.last().expect("summary").ends_with(&format!(
            "\"msg\":\"stdout lane write failed\",\"dropped\":{dropped},\"truncated\":0}}\n"
        )));
    }
}

#[test]
fn closing_waits_at_most_the_close_timeout_for_a_stuck_stdout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (open, gate) = mpsc::channel();
    let target = Gate {
        open: Arc::new(Mutex::new(gate)),
        written: Sink::default(),
    };
    let (subscriber, guard) = Builder::new(&config(dir.path()))
        .stdout(target)
        .clock(clock as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
        .build()
        .expect("logger builds");
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("stuck");
        tracing::info!("queued");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    let started = Instant::now();
    drop(guard);
    let waited = started.elapsed();
    open.send(()).ok();
    assert!(
        waited >= Duration::from_millis(1900) && waited < Duration::from_secs(4),
        "{waited:?}"
    );
    let file = file_lines(&path);
    assert!(
        file.last()
            .expect("summary")
            .ends_with("\"msg\":\"stdout lane write failed\",\"dropped\":3,\"truncated\":0}\n"),
        "{file:?}"
    );
}

struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("closed pipe"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn stdout_failures_count_as_drops() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = Builder::new(&config(dir.path()))
        .stdout(Broken)
        .clock(clock as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
        .build()
        .expect("logger builds");
    tracing::subscriber::with_default(subscriber, || tracing::info!("lost"));
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let summary = "\"msg\":\"stdout lane write failed\",\"dropped\":2,\"truncated\":0}\n";
    assert!(
        file_lines(&path)
            .last()
            .expect("summary")
            .ends_with(summary)
    );
}

#[test]
fn oversized_stdout_copies_become_truncated_summaries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let (subscriber, guard) = start(&config(dir.path()), &sink);
    let big = "q".repeat(70_000);
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(event = "e1", request_id = 7, pad = big.as_str(), "m");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let file = file_lines(&path);
    let expected = format!(
        "{{\"stdout_truncated\":true,\"stdout_original_bytes\":{},\"time\":\"2023-11-14T22:13:20Z\",\"level\":\"INFO\",\"msg\":\"m\",\"event\":\"e1\"}}\n",
        file[1].len()
    );
    let stdout = sink.lines();
    assert_eq!(stdout[1], expected);
    assert!(
        stdout[2].ends_with(
            "\"msg\":\"async stdout writer lost lines\",\"dropped\":0,\"truncated\":1}\n"
        )
    );
    assert!(
        file[2].ends_with("\"msg\":\"stdout lane write failed\",\"dropped\":0,\"truncated\":1}\n")
    );
    assert_eq!(super::super::stats(), Stats::default());
}

#[derive(Debug)]
struct FixedClock(SystemTime);

impl super::super::Clock for FixedClock {
    fn now(&self) -> SystemTime {
        self.0
    }
}

#[test]
fn custom_clock_trait_and_trace_level_emit_valid_json() {
    let sink = Sink::default();
    let mut cfg = config(std::path::Path::new("unused"));
    cfg.dir = None;
    let fixed = std::time::UNIX_EPOCH + Duration::from_hours(482_484);
    let ny = TimeZone::get("America/New_York").expect("zone");
    let (subscriber, _guard) = Builder::new(&cfg)
        .stdout(sink.clone())
        .clock(FixedClock(fixed))
        .time_zone(ny)
        .build()
        .expect("logger builds");
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("clock_check");
    });
    let lines = sink.lines();
    assert_eq!(lines.len(), 1);
    jsonv::validate(lines[0].trim_end_matches('\n')).expect("valid JSON");
    assert!(lines[0].contains("-05:00\""), "{}", lines[0]);
}
