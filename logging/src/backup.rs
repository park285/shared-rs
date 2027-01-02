use std::fmt::Write as _;
use std::fs;
use std::io;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use super::state::Clock;

pub const ARCHIVE_DIR: &str = "archive";
pub const COMPRESS_SUFFIX: &str = ".gz";
const DAY: Duration = Duration::from_hours(24);

pub fn dir_of(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[derive(Clone)]
pub struct Plan {
    pub path: PathBuf,
    pub max_backups: NonZeroU64,
    pub max_age_days: NonZeroU64,
    pub compress: bool,
    pub clock: Arc<dyn Clock>,
}

impl Plan {
    pub fn names(&self) -> Names {
        Names::for_path(&self.path)
    }

    pub fn dir(&self) -> &Path {
        dir_of(&self.path)
    }

    pub fn cutoff(&self) -> Option<Timestamp> {
        let age = DAY.checked_mul(u32::try_from(self.max_age_days.get()).ok()?)?;
        let at = self.clock.now().checked_sub(age)?;
        Timestamp::try_from(at).ok()
    }
}

pub struct Entry {
    pub name: String,
    pub kind: fs::FileType,
}

pub fn sorted_entries(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if let Ok(name) = entry.file_name().into_string() {
            entries.push(Entry { name, kind });
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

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
