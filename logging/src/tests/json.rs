use std::time::{Duration, UNIX_EPOCH};

use time::UtcOffset;

use super::super::json::{self, Dialect};
use super::super::record::{last_segments, level_text, source_text};

fn quoted(text: &str, dialect: Dialect) -> String {
    let mut out = Vec::new();
    json::string(&mut out, text, dialect);
    String::from_utf8(out).expect("UTF-8")
}

#[test]
fn log_record_escaping_keeps_line_separators_escaped() {
    let cases = [
        ("\"\\", r#""\"\\""#),
        ("\t\n\r", r#""\t\n\r""#),
        (
            "\u{8}\u{b}\u{c}\u{1a}\u{1f}\0",
            r#""\u0008\u000b\u000c\u001a\u001f\u0000""#,
        ),
        (
            "<>&\u{7f}\u{85}\u{feff}\u{200b}",
            "\"<>&\u{7f}\u{85}\u{feff}\u{200b}\"",
        ),
        ("\u{2028}\u{2029}", r#""\u2028\u2029""#),
        ("\u{e9}\u{1f600}", "\"\u{e9}\u{1f600}\""),
    ];
    for (input, expected) in cases {
        assert_eq!(
            quoted(input, Dialect::LogRecord),
            expected,
            "input {input:?}"
        );
    }
}

#[test]
fn stdout_escaping_uses_short_control_escapes() {
    let cases = [
        ("\u{8}\u{c}\u{1}", r#""\b\f\u0001""#),
        ("\u{2028}<>&\u{7f}", "\"\u{2028}<>&\u{7f}\""),
        ("\"q\\\n", r#""\"q\\\n""#),
    ];
    for (input, expected) in cases {
        assert_eq!(quoted(input, Dialect::Stdout), expected, "input {input:?}");
    }
}

#[test]
fn timestamps_use_rfc3339_nano_with_trimmed_fraction() {
    let offset = |seconds| UtcOffset::from_whole_seconds(seconds).expect("offset");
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
        assert_eq!(json::timestamp(at, offset(shift)), expected);
    }
}

#[test]
fn floats_use_json_numbers_and_non_finite_values_become_error_strings() {
    let cases = [
        (0.0, "0"),
        (-0.0, "-0"),
        (1e-7, "1e-7"),
        (1e-6, "0.000001"),
        (1e21, "1e+21"),
        (1e20, "100000000000000000000"),
        (5e-324, "5e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
        (-1.5e-10, "-1.5e-10"),
        (f64::NAN, r#""!ERROR:json: unsupported value: NaN""#),
        (f64::INFINITY, r#""!ERROR:json: unsupported value: +Inf""#),
        (
            f64::NEG_INFINITY,
            r#""!ERROR:json: unsupported value: -Inf""#,
        ),
    ];
    for (value, expected) in cases {
        let mut out = Vec::new();
        json::float(&mut out, value);
        assert_eq!(String::from_utf8(out).expect("UTF-8"), expected);
    }
}

#[test]
fn source_keeps_the_last_two_path_segments() {
    assert_eq!(last_segments("a/b/c/d.go"), "c/d.go");
    assert_eq!(last_segments("c/d.go"), "c/d.go");
    assert_eq!(last_segments("d.go"), "d.go");
    assert_eq!(last_segments("/d.go"), "/d.go");
    assert_eq!(last_segments("/x/d.go"), "x/d.go");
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
    assert_eq!(level_text(tracing::Level::TRACE), "DEBUG-4");
}
