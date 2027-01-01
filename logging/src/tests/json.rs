use std::time::{Duration, UNIX_EPOCH};

use jiff::Timestamp;

use super::super::record::{last_segments, source_text};
use super::super::{Console, json, rust_log_filter};
use super::{POLICY, Sink};

fn quoted(text: &str) -> String {
    let mut out = Vec::new();
    json::string(&mut out, text);
    String::from_utf8(out).expect("UTF-8")
}

#[test]
fn rfc8259_escaping_uses_standard_short_escapes() {
    let cases = [
        ("\"\\", r#""\"\\""#),
        ("\t\n\r", r#""\t\n\r""#),
        (
            "\u{8}\u{b}\u{c}\u{1a}\u{1f}\0",
            r#""\b\u000b\f\u001a\u001f\u0000""#,
        ),
        (
            "<>&\u{7f}\u{85}\u{feff}\u{200b}\u{2028}\u{2029}",
            "\"<>&\u{7f}\u{85}\u{feff}\u{200b}\u{2028}\u{2029}\"",
        ),
        ("\u{e9}\u{1f600}", "\"\u{e9}\u{1f600}\""),
    ];
    for (input, expected) in cases {
        let out = quoted(input);
        assert_eq!(out, expected, "input {input:?}");
        jsonv::validate(&out).expect("valid RFC 8259 JSON string");
    }
}

#[test]
fn quotes_and_controls_after_multibyte_text_round_trip() {
    for width in 0..=64 {
        let text = format!("{}한글\"\\\n\0끝", "a".repeat(width));
        assert_eq!(jsonv::from_str::<String>(&quoted(&text)).unwrap(), text);
    }
}

#[test]
fn timestamps_use_rfc3339_nano_with_trimmed_fraction() {
    let cases = [
        (
            1_796_259_723,
            456_789_999,
            0,
            "2026-12-03T01:02:03.456789999Z",
        ),
        (
            1_798_729_199,
            999_999_999,
            32_400,
            "2026-12-31T23:59:59.999999999+09:00",
        ),
        (915_258_845, 0, -12_600, "1999-01-02T03:04:05-03:30"),
        (
            1_767_290_645,
            1_000_000,
            32_400,
            "2026-01-02T03:04:05.001+09:00",
        ),
        (0, 100, 0, "1970-01-01T00:00:00.0000001Z"),
    ];
    for (seconds, nanos, shift, expected) in cases {
        let at = UNIX_EPOCH + Duration::new(seconds, nanos);
        assert_eq!(json::timestamp(at, shift), expected);
    }
}

#[test]
fn utc_timestamps_follow_the_gregorian_calendar() {
    for (seconds, expected) in [
        (0, "1970-01-01T00:00:00Z"),
        (951_782_400, "2000-02-29T00:00:00Z"),
        (1_709_251_199, "2024-02-29T23:59:59Z"),
        (4_107_542_400, "2100-03-01T00:00:00Z"),
        (253_402_300_799, "9999-12-31T23:59:59Z"),
    ] {
        let at = UNIX_EPOCH + Duration::from_secs(seconds);
        assert_eq!(json::timestamp(at, 0), expected);
    }
    for day in 0..366 * 500 {
        let at = UNIX_EPOCH + Duration::from_secs(day * 86_400 + day % 86_400);
        let expected = Timestamp::try_from(at).expect("timestamp").to_string();
        assert_eq!(json::timestamp(at, 0), expected);
    }
}

#[test]
fn floats_use_ryu_and_non_finite_values_become_null() {
    for value in [
        0.0,
        -0.0,
        1e-7,
        1e-6,
        1e21,
        1e20,
        5e-324,
        f64::MAX,
        -1.5e-10,
    ] {
        let out = json::float(value);
        let text = std::str::from_utf8(&out).expect("UTF-8");
        jsonv::validate(text).expect("valid finite float JSON");
    }
    for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(json::float(non_finite).as_ref(), b"null");
    }
}

#[test]
fn source_keeps_the_last_two_path_segments() {
    assert_eq!(last_segments("a/b/c/d.rs"), "c/d.rs");
    assert_eq!(last_segments("c/d.rs"), "c/d.rs");
    assert_eq!(last_segments("d.rs"), "d.rs");
    assert_eq!(last_segments("/d.rs"), "/d.rs");
    assert_eq!(last_segments("/x/d.rs"), "x/d.rs");
}

#[test]
fn source_text_joins_the_segments_and_line() {
    assert_eq!(
        source_text(Some("chatbot/src/app.rs"), Some(7)).as_deref(),
        Some("src/app.rs:7")
    );
    assert_eq!(source_text(None, Some(7)).as_deref(), Some(":7"));
    assert_eq!(source_text(None, None), None);
}

#[test]
fn levels_use_upper_case_names() {
    let sink = Sink::default();
    let filter = rust_log_filter(Some("trace"))
        .expect("filter")
        .expect("set");
    let subscriber = Console::writer(filter, POLICY, sink.clone()).build();
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!("error");
        tracing::warn!("warn");
        tracing::info!("info");
        tracing::debug!("debug");
        tracing::trace!("trace");
    });
    let lines = sink.lines();
    let expected = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];
    assert_eq!(lines.len(), expected.len());
    for (line, level) in lines.iter().zip(expected) {
        let record: serde_json::Value = serde_json::from_str(line).expect("JSON");
        assert_eq!(record["level"], level);
    }
}
