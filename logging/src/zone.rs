use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use jiff::tz::TimeZone;
use rustix::fs::{Mode, OFlags, open};

const LOCALTIME: &str = "/etc/localtime";
const ZONEINFO_MARK: &str = "zoneinfo/";
const MAX_ZONE_FILE_BYTES: usize = 10 << 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("time zone {0} is unknown")]
pub struct ZoneError(pub String);

pub fn local_zone(tz: Option<&OsStr>) -> Result<TimeZone, ZoneError> {
    resolve_with_localtime(tz, Path::new(LOCALTIME))
}

pub fn resolve_with_localtime(tz: Option<&OsStr>, localtime: &Path) -> Result<TimeZone, ZoneError> {
    let Some(tz) = tz else {
        return Ok(localtime_zone(localtime));
    };
    if tz.is_empty() {
        return Ok(TimeZone::UTC);
    }
    let bytes = tz.as_encoded_bytes();
    let trimmed = bytes.strip_prefix(b":").unwrap_or(bytes);
    if trimmed.is_empty() {
        return Ok(TimeZone::UTC);
    }
    TimeZone::try_system_with_tz_env(Some(trimmed))
        .map_err(|_| ZoneError(tz.to_string_lossy().into_owned()))
}

fn localtime_zone(localtime: &Path) -> TimeZone {
    if let Some(zone) = symlink_zone(localtime) {
        return zone;
    }
    let Ok(bytes) = read_regular_zone(localtime) else {
        return TimeZone::UTC;
    };
    TimeZone::tzif("", &bytes).unwrap_or(TimeZone::UTC)
}

fn symlink_zone(localtime: &Path) -> Option<TimeZone> {
    let target = fs::read_link(localtime).ok()?;
    let text = target.to_string_lossy();
    let (_, name) = text.rsplit_once(ZONEINFO_MARK)?;
    TimeZone::get(name).ok()
}

fn read_regular_zone(path: &Path) -> io::Result<Vec<u8>> {
    let fd =
        open(path, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty()).map_err(io::Error::from)?;
    let file = File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "time zone path is not a regular file",
        ));
    }
    let mut data = Vec::new();
    file.take(MAX_ZONE_FILE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_ZONE_FILE_BYTES {
        return Err(io::Error::from(io::ErrorKind::FileTooLarge));
    }
    Ok(data)
}
