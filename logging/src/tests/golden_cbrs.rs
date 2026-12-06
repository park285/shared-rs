use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use time::UtcOffset;

use super::super::{Builder, redact_diagnostic};
use super::{Sink, clock, config, file_lines, set_now, sha256_hex, without_source};
use crate::{Config, Policy};

const GOLDEN: &str = include_str!("../testdata/cbrs-golden.jsonl");
const POLICY: Policy = Policy {
    privacy_keys: &["room", "thread_id", "session_thread_id"],
    dotted_groups: false,
};

fn cbrs_config(dir: &std::path::Path) -> Config {
    Config {
        policy: POLICY,
        ..config(dir)
    }
}

#[derive(Deserialize)]
struct Row {
    shape: String,
    #[serde(default)]
    t: u64,
    #[serde(default)]
    ns: u32,
    #[serde(default)]
    o: i32,
    #[serde(default)]
    l: i32,
    #[serde(default)]
    m: String,
    s: Option<Vec<String>>,
    i: Option<Vec<i64>>,
    u: Option<Vec<u64>>,
    f: Option<Vec<String>>,
    b: Option<Vec<bool>>,
    pad: Option<(String, usize)>,
    file: Option<String>,
    file_sha256: Option<String>,
    stdout: Option<String>,
    redact: Option<(String, String)>,
}

impl Row {
    fn text(&self, index: usize) -> &str {
        &self.s.as_ref().expect("string values")[index]
    }

    fn int(&self, index: usize) -> i64 {
        self.i.as_ref().expect("int values")[index]
    }

    fn float(&self, index: usize) -> f64 {
        let bits = &self.f.as_ref().expect("float values")[index];
        f64::from_bits(u64::from_str_radix(bits, 16).expect("float bits"))
    }
}

#[derive(Debug)]
struct Chain {
    text: String,
    source: Option<Box<Self>>,
}

impl fmt::Display for Chain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl Error for Chain {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

macro_rules! at {
    ($level:expr, $($field:tt)*) => {
        match $level {
            8 => tracing::error!($($field)*),
            4 => tracing::warn!($($field)*),
            0 => tracing::info!($($field)*),
            _ => tracing::debug!($($field)*),
        }
    };
}

fn emit(row: &Row) {
    let shape: fn(&Row) = match row.shape.as_str() {
        "plain" => emit_plain,
        "display" => emit_display,
        "chain" => emit_chain,
        "keys" => emit_keys,
        "span" => emit_span,
        "big" => emit_big,
        "floats" => emit_float,
        "nomsg" => emit_without_message,
        shape => panic!("unknown shape {shape}"),
    };
    shape(row);
}

fn emit_plain(row: &Row) {
    at!(
        row.l,
        token = row.text(0),
        room = row.text(1),
        key = row.text(2),
        event = row.text(3),
        request_id = row.text(4),
        count = row.int(0),
        ratio = row.float(0),
        ok = row.b.as_ref().expect("bools")[0],
        size = row.u.as_ref().expect("uints")[0],
        "{}",
        row.m
    );
}

fn emit_display(row: &Row) {
    at!(row.l, error = %row.text(0), detail = row.text(1), "{}", row.m);
}

fn emit_keys(row: &Row) {
    at!(
        row.l,
        "Thread-Id" = row.int(0),
        "session.thread.id" = row.text(0),
        "X-Api-Key" = row.text(1),
        room_id = row.text(2),
        "Key" = row.text(3),
        msg = row.text(4),
        time = row.text(5),
        level = row.text(6),
        trace_id = row.text(7),
        span_id = row.text(8),
        "{}",
        row.m
    );
}

fn emit_span(row: &Row) {
    let span = tracing::info_span!(
        "request",
        request_id = row.text(0),
        room = row.text(1),
        trace_id = row.text(2)
    );
    let _entered = span.enter();
    at!(row.l, event = row.text(3), token = row.text(4), "{}", row.m);
}

fn emit_big(row: &Row) {
    let (unit, count) = row.pad.as_ref().expect("pad");
    let pad = unit.repeat(*count);
    at!(
        row.l,
        event = row.text(0),
        request_id = row.text(1),
        pad = pad.as_str(),
        trace_id = row.int(0),
        "{}",
        row.m
    );
}

fn emit_float(row: &Row) {
    at!(row.l, f = row.float(0), "{}", row.m);
}

fn emit_without_message(row: &Row) {
    at!(row.l, event = row.text(0));
}

fn emit_chain(row: &Row) {
    let inner = Chain {
        text: row.text(2).to_owned(),
        source: None,
    };
    let middle = Chain {
        text: row.text(1).to_owned(),
        source: Some(Box::new(inner)),
    };
    let outer = Chain {
        text: row.text(0).to_owned(),
        source: Some(Box::new(middle)),
    };
    at!(row.l, err = &outer as &(dyn Error + 'static), "{}", row.m);
}

fn replay(offset: i32, rows: &[&Row]) -> (Vec<String>, Vec<String>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let (subscriber, guard) = Builder::new(&cbrs_config(dir.path()))
        .stdout(sink.clone())
        .clock(clock)
        .offset(UtcOffset::from_whole_seconds(offset).expect("offset"))
        .build()
        .expect("logger builds");
    tracing::subscriber::with_default(subscriber, || {
        for row in rows {
            set_now(Duration::new(row.t, row.ns));
            emit(row);
        }
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    (file_lines(&path), sink.lines())
}

const MASKED_ERROR_CHAINS: [(&str, &str); 2] = [
    (
        "\"err\":\"\\nroom: \u{85}ſ: \\\"status\"",
        "\"err\":\"\\nroom: ***REDACTED*** \\\"status\"",
    ),
    (
        "\"err\":\"x: \u{feff}room: \\u0008access-tokenroom\"",
        "\"err\":\"x: \u{feff}room: ***REDACTED***\"",
    ),
];

fn rust_line(go: &str) -> String {
    MASKED_ERROR_CHAINS
        .iter()
        .fold(go.to_owned(), |line, (go, rust)| line.replace(go, rust))
}

fn check(row: &Row, file: &str, stdout: &str) -> Option<String> {
    let line = without_source(file);
    let file_ok = match (&row.file, &row.file_sha256) {
        (Some(expected), _) => rust_line(expected) == line,
        (None, Some(digest)) => sha256_hex(line.as_bytes()) == *digest,
        (None, None) => false,
    };
    let stdout_ok = row.stdout.as_ref().map_or(stdout == file, |expected| {
        *expected == without_source_bytes(stdout, file.len() - line.len())
    });
    let source_ok = file.contains(",\"source\":\"tests/golden_cbrs.rs:");
    (!(file_ok && stdout_ok && source_ok)).then(|| {
        format!(
            "{} file={file_ok} stdout={stdout_ok} source={source_ok} len={} {:?} / {:?}",
            row.shape,
            line.len(),
            &line[..line.floor_char_boundary(160)],
            &stdout[..stdout.floor_char_boundary(400)]
        )
    })
}

fn without_source_bytes(stdout: &str, source_bytes: usize) -> String {
    const FIELD: &str = "\"stdout_original_bytes\":";
    let Some(start) = stdout.find(FIELD).map(|at| at + FIELD.len()) else {
        return stdout.to_owned();
    };
    let digits = stdout[start..]
        .find(|letter: char| !letter.is_ascii_digit())
        .expect("byte count ends");
    let total: usize = stdout[start..start + digits].parse().expect("byte count");
    format!(
        "{}{}{}",
        &stdout[..start],
        total - source_bytes,
        &stdout[start + digits..]
    )
}

#[test]
fn tracing_events_render_the_recorded_lines_byte_for_byte() {
    let rows: Vec<Row> = GOLDEN
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden row"))
        .collect();
    let mut groups: BTreeMap<i32, Vec<&Row>> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.redact.is_none()) {
        groups.entry(row.o).or_default().push(row);
    }
    let mut failures = Vec::new();
    let mut compared = 0;
    for (offset, group) in &groups {
        let (file, stdout) = replay(*offset, group);
        for (index, row) in group.iter().enumerate() {
            failures.extend(check(row, &file[index + 1], &stdout[index + 1]));
            compared += 1;
        }
    }
    assert!(compared > 100, "golden corpus is too small");
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn redact_diagnostic_matches_the_recorded_expectations() {
    let pairs: Vec<(String, String)> = GOLDEN
        .lines()
        .filter_map(|line| {
            serde_json::from_str::<Row>(line)
                .expect("golden row")
                .redact
        })
        .collect();
    assert!(pairs.len() > 50);
    for (input, expected) in &pairs {
        assert_eq!(
            redact_diagnostic(input),
            expected.as_str(),
            "input {input:?}"
        );
    }
}
