use std::fmt::Write as _;
use std::time::SystemTime;

use time::{OffsetDateTime, UtcOffset};

const HEX: &[u8; 16] = b"0123456789abcdef";

#[derive(Clone, Copy)]
pub enum Dialect {
    LogRecord,
    Stdout,
}

impl Dialect {
    const fn short(self, letter: char) -> Option<&'static str> {
        match (self, letter) {
            (_, '"') => Some("\\\""),
            (_, '\\') => Some("\\\\"),
            (_, '\n') => Some("\\n"),
            (_, '\r') => Some("\\r"),
            (_, '\t') => Some("\\t"),
            (Self::Stdout, '\u{8}') => Some("\\b"),
            (Self::Stdout, '\u{c}') => Some("\\f"),
            (Self::LogRecord, '\u{2028}') => Some("\\u2028"),
            (Self::LogRecord, '\u{2029}') => Some("\\u2029"),
            _ => None,
        }
    }
}

pub fn string(out: &mut Vec<u8>, text: &str, dialect: Dialect) {
    out.push(b'"');
    let mut start = 0;
    for (index, letter) in text.char_indices() {
        let short = dialect.short(letter);
        if short.is_none() && letter >= ' ' {
            continue;
        }
        out.extend_from_slice(&text.as_bytes()[start..index]);
        if let Some(escape) = short {
            out.extend_from_slice(escape.as_bytes());
        } else {
            let byte = letter as u8;
            out.extend_from_slice(b"\\u00");
            out.push(HEX[usize::from(byte >> 4)]);
            out.push(HEX[usize::from(byte & 0x0f)]);
        }
        start = index + letter.len_utf8();
    }
    out.extend_from_slice(&text.as_bytes()[start..]);
    out.push(b'"');
}

pub fn float(out: &mut Vec<u8>, value: f64) {
    if let Some(text) = gotext::float::format_json(value) {
        out.extend_from_slice(text.as_bytes());
        return;
    }
    let shown = if value.is_nan() {
        "NaN"
    } else if value.is_sign_positive() {
        "+Inf"
    } else {
        "-Inf"
    };
    let error = format!("!ERROR:json: unsupported value: {shown}");
    string(out, &error, Dialect::LogRecord);
}

pub fn timestamp(at: SystemTime, offset: UtcOffset) -> String {
    let at = OffsetDateTime::from(at).to_offset(offset);
    let mut text = String::with_capacity(35);
    write!(
        text,
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
    .expect("write to string");
    let nanos = at.nanosecond();
    if nanos != 0 {
        let digits = format!("{nanos:09}");
        text.push('.');
        text.push_str(digits.trim_end_matches('0'));
    }
    let seconds = at.offset().whole_seconds();
    if seconds == 0 {
        text.push('Z');
    } else {
        let zone = seconds / 60;
        let sign = if zone < 0 { '-' } else { '+' };
        let zone = zone.unsigned_abs();
        write!(text, "{sign}{:02}:{:02}", zone / 60, zone % 60).expect("write to string");
    }
    text
}
