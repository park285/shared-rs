use std::time::Duration;

use super::{format, parse};

#[test]
fn format_uses_go_units() {
    for (nanos, text) in [
        (0, "0s"),
        (1, "1ns"),
        (999, "999ns"),
        (1_000, "1\u{b5}s"),
        (1_500_000, "1.5ms"),
        (1_000_000_000, "1s"),
        (3_600_000_000_000, "1h0m0s"),
        (i64::MAX.unsigned_abs(), "2562047h47m16.854775807s"),
    ] {
        assert_eq!(format(Duration::from_nanos(nanos)), text);
    }
}

#[test]
fn parse_truncates_the_exact_fraction() {
    for (text, nanos) in [
        ("0.1234567891s", 123_456_789),
        ("85.12964174637500h", 306_466_710_286_950),
        ("1.5h", 5_400_000_000_000),
        ("1m30s", 90_000_000_000),
        ("300ms", 300_000_000),
        ("0.00000000099999999999999999999s", 0),
        ("1.99999999999999999999999999999ns", 1),
    ] {
        assert_eq!(parse(text), Some(nanos), "{text}");
    }
}

#[test]
fn parse_accepts_go_duration_text() {
    for (text, nanos) in [
        ("0", 0),
        ("+0", 0),
        ("-0", 0),
        (".5s", 500_000_000),
        ("1.s", 1_000_000_000),
        ("1h2m3s4ms5us6ns", 3_723_004_005_006),
        ("1\u{b5}s", 1_000),
        ("1\u{3bc}s", 1_000),
        ("9223372036854775807ns", i64::MAX),
        ("-9223372036854775808ns", i64::MIN),
        ("2562047h47m16.854775807s", i64::MAX),
    ] {
        assert_eq!(parse(text), Some(nanos), "{text}");
    }
}

#[test]
fn parse_rejects_what_go_rejects() {
    for text in [
        "",
        ".",
        "1",
        "1e3s",
        "1_000s",
        " 1s",
        "9223372036854775808ns",
        "2562047h47m16.854775808s",
    ] {
        assert_eq!(parse(text), None, "{text:?}");
    }
}
