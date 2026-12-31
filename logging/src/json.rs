use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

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

#[cfg(all(test, feature = "file", not(shuttle)))]
pub fn float(value: f64) -> bytes::Bytes {
    if value.is_finite() {
        bytes::Bytes::copy_from_slice(ryu::Buffer::new().format_finite(value).as_bytes())
    } else {
        bytes::Bytes::from_static(b"null")
    }
}

pub fn timestamp(at: SystemTime, offset_seconds: i32) -> String {
    let elapsed = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let local = elapsed
        .as_secs()
        .cast_signed()
        .saturating_add(i64::from(offset_seconds));
    let (year, month, day) = civil_date(local.div_euclid(86_400));
    let second_of_day = local.rem_euclid(86_400);
    let mut text = String::with_capacity(35);
    write!(
        text,
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        second_of_day / 3_600,
        second_of_day / 60 % 60,
        second_of_day % 60
    )
    .expect("write to string");
    let nanos = elapsed.subsec_nanos();
    if nanos != 0 {
        write!(text, ".{nanos:09}").expect("write to string");
        text.truncate(text.trim_end_matches('0').len());
    }
    if offset_seconds == 0 {
        text.push('Z');
    } else {
        let zone_mins = offset_seconds / 60;
        let sign = if zone_mins < 0 { '-' } else { '+' };
        let abs = zone_mins.unsigned_abs();
        write!(text, "{sign}{:02}:{:02}", abs / 60, abs % 60).expect("write to string");
    }
    text
}

const DAYS_PER_ERA: i64 = 146_097;
const DAYS_FROM_ERA_START_TO_EPOCH: i64 = 719_468;

pub const fn civil_date(days: i64) -> (i64, i64, i64) {
    let shifted = days.rem_euclid(DAYS_PER_ERA) + DAYS_FROM_ERA_START_TO_EPOCH;
    let era = days.div_euclid(DAYS_PER_ERA) + shifted / DAYS_PER_ERA;
    let day_of_era = shifted % DAYS_PER_ERA;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let year = year_of_era + era * 400;
    if shifted_month < 10 {
        (year, shifted_month + 3, day)
    } else {
        (year + 1, shifted_month - 9, day)
    }
}
