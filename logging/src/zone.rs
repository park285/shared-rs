use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use time::UtcOffset;

use super::perm::O_NONBLOCK;

const MAX_ZONE_FILE_BYTES: usize = 10 << 20;

const ZONE_DIRS: [&str; 4] = [
    "/usr/share/zoneinfo/",
    "/usr/share/lib/zoneinfo/",
    "/usr/lib/locale/TZ/",
    "/etc/zoneinfo/",
];
const LOCALTIME: &str = "/etc/localtime";
const ZONEINFO_MARK: &str = "zoneinfo/";
const UTC_NAMES: [&str; 18] = [
    "UTC",
    "UCT",
    "GMT",
    "GMT0",
    "GMT+0",
    "GMT-0",
    "Greenwich",
    "Universal",
    "Zulu",
    "Etc/UTC",
    "Etc/UCT",
    "Etc/GMT",
    "Etc/GMT0",
    "Etc/GMT+0",
    "Etc/GMT-0",
    "Etc/Greenwich",
    "Etc/Universal",
    "Etc/Zulu",
];
const SEOUL_NAMES: [&str; 2] = ["Asia/Seoul", "ROK"];
const SEOUL: UtcOffset = match UtcOffset::from_hms(9, 0, 0) {
    Ok(offset) => offset,
    Err(_) => panic!("Seoul offset is a valid UTC offset"),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneError(pub String);

impl std::fmt::Display for ZoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "time zone {} is unknown or has no fixed UTC offset",
            self.0
        )
    }
}

impl std::error::Error for ZoneError {}

pub fn local_offset(tz: Option<OsString>) -> Result<UtcOffset, ZoneError> {
    resolve(tz, Path::new(LOCALTIME), &ZONE_DIRS)
}

pub fn resolve(
    tz: Option<OsString>,
    localtime: &Path,
    zone_dirs: &[&str],
) -> Result<UtcOffset, ZoneError> {
    let Some(tz) = tz else {
        return localtime_offset(localtime);
    };
    let tz = tz.to_string_lossy();
    let name = tz.trim_prefix(':');
    if name.is_empty() {
        return Ok(UtcOffset::UTC);
    }
    if let Some(offset) = known(name) {
        return Ok(offset);
    }
    let candidates: Vec<PathBuf> = if name.starts_with('/') {
        vec![PathBuf::from(name)]
    } else {
        zone_dirs
            .iter()
            .map(|dir| Path::new(dir).join(name))
            .collect()
    };
    candidates
        .iter()
        .filter_map(|path| read_zone(path).ok())
        .find(|data| data.starts_with(b"TZif"))
        .and_then(|data| footer_offset(&data))
        .ok_or_else(|| ZoneError(name.to_owned()))
}

fn localtime_offset(localtime: &Path) -> Result<UtcOffset, ZoneError> {
    let linked = fs::read_link(localtime).ok().and_then(|target| {
        let target = target.to_string_lossy().into_owned();
        let (_, name) = target.rsplit_once(ZONEINFO_MARK)?;
        known(name)
    });
    if let Some(offset) = linked {
        return Ok(offset);
    }
    read_zone(localtime).map_or(Ok(UtcOffset::UTC), |data| {
        footer_offset(&data).ok_or_else(|| ZoneError(localtime.display().to_string()))
    })
}

fn read_zone(path: &Path) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)?;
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

fn known(name: &str) -> Option<UtcOffset> {
    if UTC_NAMES.contains(&name) {
        Some(UtcOffset::UTC)
    } else if SEOUL_NAMES.contains(&name) {
        Some(SEOUL)
    } else {
        None
    }
}

pub fn footer_offset(data: &[u8]) -> Option<UtcOffset> {
    if !data.starts_with(b"TZif") || data.get(4).is_none_or(|version| *version < b'2') {
        return None;
    }
    let body = data.strip_suffix(b"\n")?;
    let start = body.iter().rposition(|byte| *byte == b'\n')? + 1;
    let footer = std::str::from_utf8(&body[start..]).ok()?;
    posix_offset(footer)
}

fn posix_offset(rule: &str) -> Option<UtcOffset> {
    let rest = if let Some(quoted) = rule.strip_prefix('<') {
        quoted.split_once('>')?.1
    } else {
        let letters = rule.bytes().take_while(u8::is_ascii_alphabetic).count();
        if letters < 3 {
            return None;
        }
        &rule[letters..]
    };
    let digits = rest
        .bytes()
        .take_while(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b':'))
        .count();
    if digits == 0 || digits != rest.len() {
        return None;
    }
    let (west, clock) = match rest.as_bytes()[0] {
        b'-' => (false, &rest[1..]),
        b'+' => (true, &rest[1..]),
        _ => (true, rest),
    };
    let mut parts = clock.split(':');
    let hours = clock_field(parts.next()?)?;
    let minutes = parts.next().map_or(Some(0), clock_field)?;
    let seconds = parts.next().map_or(Some(0), clock_field)?;
    if parts.next().is_some() || hours > 24 || minutes > 59 || seconds > 59 {
        return None;
    }
    let total = hours * 3600 + minutes * 60 + seconds;
    UtcOffset::from_whole_seconds(if west { -total } else { total }).ok()
}

fn clock_field(text: &str) -> Option<i32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}
