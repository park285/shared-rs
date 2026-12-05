use std::error::Error;
use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use time::UtcOffset;

use super::super::{Builder, redact_diagnostic};
use super::{Sink, clock, config, file_lines, set_now, sha256_hex, without_source};

const GOLDEN: &str = include_str!("../testdata/golden.jsonl");
const SOURCE: &str = ",\"source\":\"tests/golden.rs:";

#[derive(Deserialize)]
struct Row {
    shape: String,
    #[serde(default)]
    mode: String,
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
    stdout_sha256: Option<String>,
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
        "privacy" => emit_privacy,
        "chain" => emit_chain,
        "group" => emit_group,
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

fn emit_privacy(row: &Row) {
    at!(
        row.l,
        room_name = row.text(0),
        chat_id = row.text(1),
        user_name = row.text(2),
        thread_id = row.int(0),
        room_id = row.text(3),
        "X-Api-Key" = row.text(4),
        "Key" = row.text(5),
        msg = row.text(6),
        time = row.text(7),
        level = row.text(8),
        trace_id = row.text(9),
        "{}",
        row.m
    );
}

fn emit_group(row: &Row) {
    at!(
        row.l,
        "runners.count" = row.int(0),
        "panic.type" = row.text(0),
        "a.b.c" = row.text(1),
        "a.d" = row.int(1),
        "target.room" = row.text(2),
        "target.key" = row.text(3),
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
    at!(row.l, error = &outer as &(dyn Error + 'static), "{}", row.m);
}

fn matches(line: &str, text: Option<&String>, digest: Option<&String>) -> bool {
    match (text, digest) {
        (Some(expected), _) => expected == line,
        (None, Some(digest)) => sha256_hex(line.as_bytes()) == *digest,
        (None, None) => false,
    }
}

struct Replay {
    file: Vec<String>,
    stdout: Vec<String>,
    skip: usize,
}

fn replay(mode: &str, offset: i32, rows: &[&Row]) -> Replay {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let mut settings = config(dir.path());
    if mode == "console" {
        settings.dir = None;
    }
    let (subscriber, guard) = Builder::new(&settings)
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
    let path = guard.path().map(std::path::Path::to_path_buf);
    drop(guard);
    let file = path.map_or_else(Vec::new, |path| file_lines(&path));
    let skip = usize::from(!file.is_empty());
    Replay {
        file,
        stdout: sink.lines(),
        skip,
    }
}

fn check_file_row(row: &Row, file: &str, stdout: &str) -> Option<String> {
    let line = without_source(file);
    let file_ok = matches(&line, row.file.as_ref(), row.file_sha256.as_ref());
    let stdout_ok = row.stdout.as_ref().map_or(stdout == file, |expected| {
        *expected == without_source_bytes(stdout, file.len() - line.len())
    });
    let source_ok = file.contains(SOURCE);
    (!(file_ok && stdout_ok && source_ok)).then(|| {
        format!(
            "{} file={file_ok} stdout={stdout_ok} source={source_ok} {:?} / {:?}",
            row.shape,
            &line[..line.floor_char_boundary(300)],
            &stdout[..stdout.floor_char_boundary(300)]
        )
    })
}

fn check_console_row(row: &Row, stdout: &str) -> Option<String> {
    let line = without_source(stdout);
    let ok =
        matches(&line, row.stdout.as_ref(), row.stdout_sha256.as_ref()) && stdout.contains(SOURCE);
    (!ok).then(|| {
        format!(
            "{} console {:?}",
            row.shape,
            &line[..line.floor_char_boundary(300)]
        )
    })
}

fn without_time(line: &str) -> String {
    const KEY: &str = "\"time\":\"";
    let Some(start) = line.find(KEY).map(|at| at + KEY.len()) else {
        return line.to_owned();
    };
    let end = start + line[start..].find('"').expect("time value ends");
    format!("{}{}", &line[..start], &line[end..])
}

fn tail_of(replay: &Replay, rows: usize) -> Vec<String> {
    let mut tail: Vec<String> = replay.stdout[rows + replay.skip..].to_vec();
    if replay.skip == 1 {
        tail.extend_from_slice(&replay.file[rows + 1..]);
    }
    tail.iter().map(|line| without_time(line)).collect()
}

fn check_run(rows: &[&Row], tail: &Row, failures: &mut Vec<String>) -> usize {
    let replay = replay(&tail.mode, rows[0].o, rows);
    for (index, row) in rows.iter().enumerate() {
        let stdout = &replay.stdout[index + replay.skip];
        let failure = if replay.skip == 1 {
            check_file_row(row, &replay.file[index + 1], stdout)
        } else {
            check_console_row(row, stdout)
        };
        failures.extend(failure);
    }
    let expected: Vec<String> = tail
        .s
        .iter()
        .flatten()
        .map(|line| without_time(line))
        .collect();
    let actual = tail_of(&replay, rows.len());
    if actual != expected {
        failures.push(format!("{} tail {actual:?} / {expected:?}", tail.mode));
    }
    rows.len()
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

fn rows() -> Vec<Row> {
    GOLDEN
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden row"))
        .collect()
}

#[test]
fn tracing_events_render_the_go_recorded_lines_byte_for_byte() {
    let rows = rows();
    let mut failures = Vec::new();
    let mut compared = 0;
    let mut pending: Vec<&Row> = Vec::new();
    for row in rows.iter().filter(|row| row.redact.is_none()) {
        if row.shape == "tail" {
            compared += check_run(&pending, row, &mut failures);
            pending.clear();
        } else {
            pending.push(row);
        }
    }
    assert!(pending.is_empty(), "rows after the last tail");
    assert!(compared > 250, "golden corpus is too small");
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

const IMPROVED: [(&str, &str); 4] = [
    ("Cookie: ;sid=abc", "Cookie: ***REDACTED***"),
    (
        "authorization: , Basic abc\r\nnext",
        "authorization: ***REDACTED***\r\nnext",
    ),
    (
        "x proxy-authorization=&sid=abc&y=1",
        "x proxy-authorization=***REDACTED***",
    ),
    (
        "\"auth_header\": ;q=1\nok",
        "\"auth_header\": ***REDACTED***\nok",
    ),
];

#[test]
fn redact_diagnostic_matches_go_except_the_reported_improvements() {
    let pairs: Vec<(String, String)> = rows().into_iter().filter_map(|row| row.redact).collect();
    assert!(pairs.len() > 50);
    let mut failures = Vec::new();
    for (input, go) in &pairs {
        let expected = IMPROVED
            .iter()
            .find(|(improved, _)| improved == input)
            .map_or(go.as_str(), |(_, rust)| rust);
        let actual = redact_diagnostic(input);
        if actual != expected {
            failures.push(format!(
                "{input:?} -> {actual:?}, want {expected:?} (go {go:?})"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
