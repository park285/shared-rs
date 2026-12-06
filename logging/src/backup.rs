use std::fmt::Write as _;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    prefix: String,
    ext: String,
}

impl Names {
    pub fn of(base: &str) -> Self {
        let ext = base.rfind('.').map_or("", |dot| &base[dot..]);
        Self {
            prefix: format!("{}-", &base[..base.len() - ext.len()]),
            ext: ext.to_owned(),
        }
    }

    pub fn ext(&self) -> &str {
        &self.ext
    }

    pub fn backup(&self, at: Timestamp) -> String {
        format!("{}{}{}", self.prefix, format_stamp(at), self.ext)
    }

    pub fn matches(&self, name: &str, suffix: &str) -> bool {
        name.starts_with(&self.prefix) && name.ends_with(suffix)
    }

    pub fn parse(&self, name: &str, suffix: &str) -> Option<Timestamp> {
        let stamp = name.strip_prefix(&self.prefix)?.strip_suffix(suffix)?;
        parse_stamp(stamp)
    }
}

pub fn format_stamp(at: Timestamp) -> String {
    let dt = TimeZone::UTC.to_datetime(at);
    let millis = dt.subsec_nanosecond() / 1_000_000;
    let mut text = String::with_capacity(23);
    write!(
        text,
        "{:04}-{:02}-{:02}T{:02}-{:02}-{:02}.{:03}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        millis
    )
    .expect("write to string");
    text
}

pub fn parse_stamp(stamp: &str) -> Option<Timestamp> {
    let [year, month, day, hour, minute, second, millis] = fields(stamp)?;
    let date = Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()?;
    let nanos = i32::try_from(millis.checked_mul(1_000_000)?).ok()?;
    let time = Time::new(
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        nanos,
    )
    .ok()?;
    TimeZone::UTC
        .to_timestamp(DateTime::from_parts(date, time))
        .ok()
}

fn fields(stamp: &str) -> Option<[u32; 7]> {
    let mut cursor = Cursor(stamp.as_bytes());
    let year = cursor.fixed(4)?;
    let month = cursor.after(b'-')?.fixed(2)?;
    let day = cursor.after(b'-')?.fixed(2)?;
    let hour = cursor.after(b'T')?.loose()?;
    let minute = cursor.after(b'-')?.fixed(2)?;
    let second = cursor.after(b'-')?.fixed(2)?;
    let millis = cursor.fraction()?;
    cursor
        .0
        .is_empty()
        .then_some([year, month, day, hour, minute, second, millis])
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn after(&mut self, expected: u8) -> Option<&mut Self> {
        let (&first, rest) = self.0.split_first()?;
        if first != expected {
            return None;
        }
        self.0 = rest;
        Some(self)
    }

    fn fixed(&mut self, width: usize) -> Option<u32> {
        let digits = self.0.get(..width)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.0 = &self.0[width..];
        Some(number(digits))
    }

    fn loose(&mut self) -> Option<u32> {
        let width = match self.0 {
            [first, second, ..] if first.is_ascii_digit() && second.is_ascii_digit() => 2,
            [first, ..] if first.is_ascii_digit() => 1,
            _ => return None,
        };
        self.fixed(width)
    }

    fn fraction(&mut self) -> Option<u32> {
        let (&mark, rest) = self.0.split_first()?;
        if mark != b'.' && mark != b',' {
            return None;
        }
        let field = rest.get(..3)?;
        self.0 = &rest[3..];
        let (negative, digits) = match field.split_first() {
            Some((b'-', digits)) => (true, digits),
            Some((b'+', digits)) => (false, digits),
            _ => (false, field),
        };
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let value = number(digits);
        (!negative || value == 0).then_some(value)
    }
}

fn number(digits: &[u8]) -> u32 {
    digits
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}
