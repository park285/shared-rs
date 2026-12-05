#[cfg(test)]
mod tests;

use std::time::Duration;

const LIMIT: u64 = 1 << 63;
const NANOS_PER_SECOND: u128 = 1_000_000_000;
const UNITS: [(&str, u64); 8] = [
    ("ns", 1),
    ("us", 1_000),
    ("\u{b5}s", 1_000),
    ("\u{3bc}s", 1_000),
    ("ms", 1_000_000),
    ("s", 1_000_000_000),
    ("m", 60_000_000_000),
    ("h", 3_600_000_000_000),
];

pub fn format(duration: Duration) -> String {
    let nanos = duration.as_nanos();
    match nanos {
        0 => "0s".to_owned(),
        1..1_000 => format!("{nanos}ns"),
        1_000..1_000_000 => format!("{}\u{b5}s", decimal(nanos, 3)),
        1_000_000..NANOS_PER_SECOND => format!("{}ms", decimal(nanos, 6)),
        _ => clock(nanos),
    }
}

fn clock(nanos: u128) -> String {
    let seconds = nanos / NANOS_PER_SECOND;
    let fraction = decimal(
        seconds % 60 * NANOS_PER_SECOND + nanos % NANOS_PER_SECOND,
        9,
    );
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 {
        format!("{hours}h{minutes}m{fraction}s")
    } else if minutes > 0 {
        format!("{minutes}m{fraction}s")
    } else {
        format!("{fraction}s")
    }
}

fn decimal(value: u128, places: usize) -> String {
    let unit = 10_u128.pow(u32::try_from(places).unwrap_or(u32::MAX));
    let (whole, rest) = (value / unit, value % unit);
    if rest == 0 {
        return whole.to_string();
    }
    let digits = format!("{rest:0places$}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

pub fn parse(text: &str) -> Option<i64> {
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if body == "0" {
        return Some(0);
    }
    if body.is_empty() {
        return None;
    }
    let mut rest = body;
    let mut total: u64 = 0;
    while !rest.is_empty() {
        let (value, after) = component(rest)?;
        total = total.checked_add(value).filter(|sum| *sum <= LIMIT)?;
        rest = after;
    }
    if negative {
        0_i64.checked_sub_unsigned(total)
    } else {
        i64::try_from(total).ok()
    }
}

fn component(text: &str) -> Option<(u64, &str)> {
    if !text.starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
        return None;
    }
    let (whole, rest) = leading_int(text)?;
    let has_whole = rest.len() != text.len();
    let (fraction, scale, has_fraction, rest) = rest
        .strip_prefix('.')
        .map_or((0, 1.0, false, rest), leading_fraction);
    if !has_whole && !has_fraction {
        return None;
    }
    let unit_end = rest
        .find(|c: char| c == '.' || c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (name, rest) = rest.split_at(unit_end);
    let unit = UNITS.iter().find(|(unit, _)| *unit == name)?.1;
    if whole > LIMIT / unit {
        return None;
    }
    let value = (whole * unit)
        .checked_add(fraction_nanos(fraction, unit, scale))
        .filter(|value| *value <= LIMIT)?;
    Some((value, rest))
}

fn leading_int(text: &str) -> Option<(u64, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let mut value: u64 = 0;
    for byte in text[..digits].bytes() {
        value = value
            .checked_mul(10)?
            .checked_add(u64::from(byte - b'0'))
            .filter(|value| *value <= LIMIT)?;
    }
    Some((value, &text[digits..]))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Go time.ParseDuration은 소수 부분을 float64로 계산해 나노초 미만을 버린다: 같은 반올림과 버림을 따라야 나노초 값이 같다"
)]
fn fraction_nanos(fraction: u64, unit: u64, scale: f64) -> u64 {
    if fraction == 0 {
        return 0;
    }
    (fraction as f64 * (unit as f64 / scale)) as u64
}

fn leading_fraction(text: &str) -> (u64, f64, bool, &str) {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (mut value, mut scale, mut overflow) = (0_u64, 1.0_f64, false);
    for byte in text[..digits].bytes() {
        if overflow || value > (LIMIT - 1) / 10 {
            overflow = true;
            continue;
        }
        let next = value * 10 + u64::from(byte - b'0');
        if next > LIMIT {
            overflow = true;
            continue;
        }
        value = next;
        scale *= 10.0;
    }
    (value, scale, digits > 0, &text[digits..])
}
