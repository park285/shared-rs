use std::fmt;
use std::time::{Duration, Instant};

use super::super::record::{BLOCKED_RESOLUTION, BLOCKED_TOO_LARGE, VALUE_LIMIT};
use super::super::redact::redact_diagnostic;
use super::{Sink, config, file_lines, start};

const REDACT_BUDGET: Duration = Duration::from_secs(5);
const EVENT_BUDGET: Duration = Duration::from_secs(20);

fn near_cap(unit: &str) -> String {
    unit.repeat((VALUE_LIMIT - 1) / unit.len())
}

#[test]
fn adversarial_diagnostics_near_the_cap_stay_within_budget() {
    let units = [
        "a=",
        "token=",
        "token=\"\\\"",
        "bearer ",
        "?key=",
        "a://b@",
        "\u{212a}",
        "Cookie: ",
        "x:",
        " :",
        "a.b-c_d",
    ];
    for unit in units {
        let input = near_cap(unit);
        let started = Instant::now();
        let output = redact_diagnostic(&input);
        let elapsed = started.elapsed();
        assert!(elapsed < REDACT_BUDGET, "unit {unit:?} took {elapsed:?}");
        assert!(
            output.len() <= input.len() * 8,
            "unit {unit:?} grew too much"
        );
    }
}

#[test]
fn rendered_values_are_scanned_within_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let many = near_cap("\"ab\" ");
    let half = &many[..many.len() / 2];
    let rooms = near_cap("room=x ");
    let started = Instant::now();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(key = %many, "short literals");
        tracing::info!(key = ?half, "one escaped literal");
        tracing::info!(shown = %rooms, "many privacy assignments");
    });
    let elapsed = started.elapsed();
    assert!(elapsed < EVENT_BUDGET, "events took {elapsed:?}");
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let lines = file_lines(&path);
    assert!(lines[1].contains("\"key\":\"\\\"ab\\\" \\\"ab"));
    assert!(lines[2].contains("\"key\":\"\\\"\\\\\\\"ab\\\\\\\" "));
    assert!(lines[3].contains("\"shown\":\"room=***REDACTED*** room=***REDACTED*** "));
}

struct Endless(usize);

impl fmt::Debug for Endless {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let chunk = "y".repeat(4096);
        for _ in 0..self.0 {
            f.write_str(&chunk)?;
        }
        Ok(())
    }
}

#[test]
fn a_formatter_cannot_return_partial_text_after_exceeding_the_limit() {
    struct Forgiving<'a>(&'a str);

    impl fmt::Debug for Forgiving<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let _ = f.write_str(self.0);
            let _ = f.write_str("!");
            Ok(())
        }
    }

    struct Failed;

    impl fmt::Debug for Failed {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("incomplete")?;
            Err(fmt::Error)
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let (subscriber, guard) = start(&config(dir.path()), &Sink::default());
    let exact = "x".repeat(VALUE_LIMIT);
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(over = ?Forgiving(&exact), exact = ?Forgiving(&exact[1..]), failed = ?Failed, "bounds");
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let event: serde_json::Value = serde_json::from_str(&file_lines(&path)[1]).expect("JSON");
    assert_eq!(event["over"], BLOCKED_TOO_LARGE);
    assert_eq!(event["failed"], BLOCKED_RESOLUTION);
    assert_eq!(event["exact"], format!("{}!", &exact[1..]));
}

#[test]
fn oversized_values_are_blocked_without_formatting_them_fully() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let (subscriber, guard) = start(&config(dir.path()), &sink);
    let big = "z".repeat(VALUE_LIMIT + 1);
    let started = Instant::now();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(text = big.as_str(), debug = ?Endless(1 << 20), fine = ?Endless(1), "{}", big);
    });
    assert!(started.elapsed() < EVENT_BUDGET);
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let line = file_lines(&path).swap_remove(1);
    let blocked = format!("\"{BLOCKED_TOO_LARGE}\"");
    assert_eq!(line.matches(&blocked).count(), 3, "{}", &line[..200]);
    assert!(line.contains(&format!("\"fine\":\"{}\"", "y".repeat(4096))));
}

macro_rules! wide_event {
    ($value:expr) => {
        tracing::warn!(
            a0 = $value,
            a1 = $value,
            a2 = $value,
            a3 = $value,
            a4 = $value,
            a5 = $value,
            a6 = $value,
            a7 = $value,
            a8 = $value,
            a9 = $value,
            b0 = $value,
            b1 = $value,
            b2 = $value,
            b3 = $value,
            b4 = $value,
            b5 = $value,
            b6 = $value,
            b7 = $value,
            b8 = $value,
            b9 = $value,
            c0 = $value,
            c1 = $value,
            c2 = $value,
            c3 = $value,
            c4 = $value,
            c5 = $value,
            c6 = $value,
            c7 = $value,
            c8 = $value,
            c9 = $value,
            d0 = $value,
            "{}",
            $value
        )
    };
}

#[test]
fn widest_event_of_near_cap_fields_stays_within_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let (subscriber, guard) = start(&config(dir.path()), &sink);
    let value = near_cap("a=b token=c ");
    let started = Instant::now();
    tracing::subscriber::with_default(subscriber, || wide_event!(value.as_str()));
    let elapsed = started.elapsed();
    assert!(elapsed < EVENT_BUDGET, "event took {elapsed:?}");
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    let lines = file_lines(&path);
    assert!(lines[1].len() > 31 * (VALUE_LIMIT / 2));
    assert!(
        lines[2].contains("\"msg\":\"stdout lane write failed\",\"dropped\":0,\"truncated\":1")
    );
    let stdout = sink.lines();
    assert!(
        stdout
            .iter()
            .any(|line| line.starts_with("{\"stdout_truncated\":true"))
    );
}
