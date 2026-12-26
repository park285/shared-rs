use std::time::{Duration, UNIX_EPOCH};

use jiff::tz::{Offset, TimeZone};

use super::super::json;
use super::super::record::{last_segments, level_text, source_text};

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
    let zone = |seconds| TimeZone::fixed(Offset::from_seconds(seconds).expect("offset"));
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
        assert_eq!(json::timestamp(at, &zone(shift)), expected);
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
    assert_eq!(level_text(tracing::Level::ERROR), "ERROR");
    assert_eq!(level_text(tracing::Level::WARN), "WARN");
    assert_eq!(level_text(tracing::Level::INFO), "INFO");
    assert_eq!(level_text(tracing::Level::DEBUG), "DEBUG");
    assert_eq!(level_text(tracing::Level::TRACE), "TRACE");
}
