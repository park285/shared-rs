use std::fmt::Write as _;
use std::time::SystemTime;

use bytes::Bytes;
use jiff::Timestamp;
use jiff::tz::TimeZone;

const HEX: &[u8; 16] = b"0123456789abcdef";

pub fn string(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    let mut start = 0;
    for (index, letter) in text.char_indices() {
        let short = short_escape(letter);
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

const fn short_escape(letter: char) -> Option<&'static str> {
    match letter {
        '"' => Some("\\\""),
        '\\' => Some("\\\\"),
        '\u{8}' => Some("\\b"),
        '\u{c}' => Some("\\f"),
        '\n' => Some("\\n"),
        '\r' => Some("\\r"),
        '\t' => Some("\\t"),
        _ => None,
    }
}

pub fn integer<I: itoa::Integer>(value: I) -> Bytes {
    Bytes::copy_from_slice(itoa::Buffer::new().format(value).as_bytes())
}

pub fn float(value: f64) -> Bytes {
    if value.is_finite() {
        Bytes::copy_from_slice(ryu::Buffer::new().format_finite(value).as_bytes())
    } else {
        Bytes::from_static(b"null")
    }
}

pub fn timestamp(at: SystemTime, zone: &TimeZone) -> String {
    let ts = Timestamp::try_from(at).unwrap_or(Timestamp::UNIX_EPOCH);
    let dt = zone.to_datetime(ts);
    let offset = zone.to_offset(ts);
    let mut text = String::with_capacity(35);
    write!(
        text,
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
    .expect("write to string");
    let nanos = dt.subsec_nanosecond();
    if nanos != 0 {
        write!(text, ".{nanos:09}").expect("write to string");
        text.truncate(text.trim_end_matches('0').len());
    }
    let seconds = offset.seconds();
    if seconds == 0 {
        text.push('Z');
    } else {
        let zone_mins = seconds / 60;
        let sign = if zone_mins < 0 { '-' } else { '+' };
        let abs = zone_mins.unsigned_abs();
        write!(text, "{sign}{:02}:{:02}", abs / 60, abs % 60).expect("write to string");
    }
    text
}
