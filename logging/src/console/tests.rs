#![cfg(not(shuttle))]

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use serde_json::{Value, json};
use tracing::subscriber::with_default;
use tracing_subscriber::filter::{LevelFilter, Targets};

use super::super::{Policy, lock, rust_log_filter};
use super::{Console, is_journal};

const POLICY: Policy = Policy {
    privacy_keys: &["room"],
    dotted_groups: false,
};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Sink {
    fn lines(&self) -> Vec<String> {
        let written = String::from_utf8(lock(&self.0).clone()).expect("UTF-8");
        written.lines().map(str::to_owned).collect()
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        lock(&self.0).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn console(filter: &str, sink: &Sink) -> Console {
    let filter = rust_log_filter(Some(filter)).expect("filter").expect("set");
    Console::writer(filter, POLICY, sink.clone())
        .clock((|| UNIX_EPOCH + Duration::from_secs(1_700_000_000)) as fn() -> SystemTime)
        .time_zone(TimeZone::UTC)
}

fn written(console: Console, sink: &Sink, emit: impl FnOnce()) -> Vec<String> {
    with_default(console.build().expect("subscriber"), emit);
    sink.lines()
}

#[test]
fn each_target_keeps_its_own_level() {
    let sink = Sink::default();
    let lines = written(
        console("warn,app::health=trace,app::quiet=off", &sink),
        &sink,
        || {
            tracing::info!(target: "app", "hidden");
            tracing::warn!(target: "app", "default");
            tracing::trace!(target: "app::health::probe", "nested");
            tracing::error!(target: "app::quiet", "silenced");
        },
    );
    let shown: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect();
    let seen: Vec<(&Value, &Value)> = shown
        .iter()
        .map(|line| (&line["level"], &line["msg"]))
        .collect();
    assert_eq!(
        seen,
        [
            (&json!("WARN"), &json!("default")),
            (&json!("TRACE"), &json!("nested")),
        ]
    );
}

#[test]
fn the_target_is_written_on_request_without_hiding_a_field_of_that_name() {
    let emit = || tracing::info!(target: "app", target = "field", room = "r1", "event");
    let sink = Sink::default();
    let lines = written(console("info", &sink).with_target(), &sink, emit);
    jsonv::validate(&lines[0]).expect("unique keys");
    let line: Value = serde_json::from_str(&lines[0]).expect("JSON");
    assert_eq!(line["target"], "app");
    assert_eq!(line["fields"], json!({"target": "field"}));
    assert_eq!(line["room"], "***REDACTED***");
    assert_eq!(line["time"], "2023-11-14T22:13:20Z");

    let sink = Sink::default();
    let lines = written(console("info", &sink), &sink, emit);
    let line: Value = serde_json::from_str(&lines[0]).expect("JSON");
    assert_eq!(line["target"], "field");
}

#[test]
fn journal_lines_start_with_their_priority() {
    let sink = Sink::default();
    let journal = Console {
        journal: true,
        ..console("trace", &sink)
    };
    let lines = written(journal, &sink, || {
        tracing::error!("e");
        tracing::warn!("w");
        tracing::info!("i");
        tracing::debug!("d");
        tracing::trace!("t");
    });
    let prefixes: Vec<&str> = lines.iter().map(|line| &line[..4]).collect();
    assert_eq!(prefixes, ["<3>{", "<4>{", "<5>{", "<6>{", "<7>{"]);
}

#[test]
fn only_the_announced_stream_counts_as_the_journal() {
    let file = tempfile::tempfile().expect("file");
    let metadata = file.metadata().expect("metadata");
    let own = format!("{}:{}", metadata.dev(), metadata.ino());
    assert!(is_journal(Some(OsStr::new(&own)), &file));
    let other = File::open("/dev/null").expect("null device");
    assert!(!is_journal(Some(OsStr::new(&own)), &other));
    for announced in [None, Some(""), Some("9"), Some("9:x")] {
        assert!(
            !is_journal(announced.map(OsStr::new), &file),
            "{announced:?}"
        );
    }
}

#[test]
fn the_standard_streams_build_a_subscriber() {
    let filter = Targets::new().with_default(LevelFilter::OFF);
    for console in [
        Console::stdout(filter.clone(), POLICY),
        Console::stderr(filter, POLICY),
    ] {
        console
            .time_zone(TimeZone::UTC)
            .build()
            .expect("subscriber");
    }
}
