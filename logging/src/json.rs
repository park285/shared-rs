use std::fmt::Write as _;
use std::time::SystemTime;

use bytes::Bytes;
use jiff::Timestamp;
use jiff::tz::TimeZone;

const HEX: &[u8; 16] = b"0123456789abcdef";

const fn needs_escape(byte: u8) -> bool {
    matches!(byte, 0..=0x1f | b'"' | b'\\')
}

pub fn string(out: &mut Vec<u8>, text: &str) {
    const BLOCK: usize = 16;
    out.push(b'"');
    let bytes = text.as_bytes();
    let (blocks, _) = bytes.as_chunks::<BLOCK>();
    let plain = blocks
        .iter()
        .take_while(|block| {
            !block
                .iter()
                .fold(false, |any, &byte| any | needs_escape(byte))
        })
        .count()
        * BLOCK;
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate().skip(plain) {
        if !needs_escape(byte) {
            continue;
        }
        out.extend_from_slice(&bytes[start..index]);
        if let Some(escape) = short_escape(byte) {
            out.extend_from_slice(escape);
        } else {
            out.extend_from_slice(b"\\u00");
            out.push(HEX[usize::from(byte >> 4)]);
            out.push(HEX[usize::from(byte & 0x0f)]);
        }
        start = index + 1;
    }
    out.extend_from_slice(&bytes[start..]);
    out.push(b'"');
}

const fn short_escape(byte: u8) -> Option<&'static [u8; 2]> {
    match byte {
        b'"' => Some(b"\\\""),
        b'\\' => Some(b"\\\\"),
        8 => Some(b"\\b"),
        12 => Some(b"\\f"),
        b'\n' => Some(b"\\n"),
        b'\r' => Some(b"\\r"),
        b'\t' => Some(b"\\t"),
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
