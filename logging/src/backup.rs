use std::fmt::Write as _;
use std::path::Path;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    prefix: String,
    ext: String,
}

impl Names {
    pub fn for_path(path: &Path) -> Self {
        Self::of(&path.file_name().unwrap_or_default().to_string_lossy())
    }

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
    let civil = DateTime::strptime("%Y-%m-%dT%H-%M-%S%.f", stamp).ok()?;
    TimeZone::UTC
        .to_timestamp(civil)
        .ok()
        .filter(|at| format_stamp(*at) == stamp)
}
