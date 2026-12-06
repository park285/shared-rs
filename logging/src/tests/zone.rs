use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use jiff::tz::TimeZone;

use super::super::json;
use super::super::zone::{local_zone, resolve_with_localtime};

#[test]
fn iana_zones_support_dst_transitions() {
    let ny = local_zone(Some(OsStr::new("America/New_York"))).expect("America/New_York");
    let winter = UNIX_EPOCH + Duration::from_hours(482_484);
    let summer = UNIX_EPOCH + Duration::from_hours(486_828);
    assert!(json::timestamp(winter, &ny).ends_with("-05:00"));
    assert!(json::timestamp(summer, &ny).ends_with("-04:00"));

    let london = local_zone(Some(OsStr::new("Europe/London"))).expect("Europe/London");
    assert!(json::timestamp(winter, &london).ends_with('Z'));
    assert!(json::timestamp(summer, &london).ends_with("+01:00"));

    let seoul = local_zone(Some(OsStr::new("Asia/Seoul"))).expect("Asia/Seoul");
    assert!(json::timestamp(winter, &seoul).ends_with("+09:00"));
    assert!(json::timestamp(summer, &seoul).ends_with("+09:00"));
}

#[test]
fn empty_and_colon_prefixed_tz_resolve_or_error_properly() {
    assert_eq!(local_zone(Some(OsStr::new(""))), Ok(TimeZone::UTC));
    assert_eq!(local_zone(Some(OsStr::new(":"))), Ok(TimeZone::UTC));
    assert!(local_zone(Some(OsStr::new(":Asia/Seoul"))).is_ok());
    assert!(local_zone(Some(OsStr::new("Mars/Base"))).is_err());
}

#[test]
fn missing_or_unreadable_localtime_falls_back_to_utc() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing");
    assert_eq!(resolve_with_localtime(None, &missing), Ok(TimeZone::UTC));

    let garbage = dir.path().join("garbage");
    fs::write(&garbage, b"not tzif").expect("write");
    assert_eq!(resolve_with_localtime(None, &garbage), Ok(TimeZone::UTC));

    let fifo = dir.path().join("fifo");
    let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
    assert!(made.success());
    assert_eq!(resolve_with_localtime(None, &fifo), Ok(TimeZone::UTC));

    let localtime = dir.path().join("localtime");
    symlink("/usr/share/zoneinfo/Asia/Seoul", &localtime).expect("symlink");
    let resolved = resolve_with_localtime(None, &localtime).expect("symlink zone");
    assert_eq!(resolved.iana_name(), Some("Asia/Seoul"));
    assert_eq!(
        resolve_with_localtime(None, Path::new("/nonexistent/localtime")),
        Ok(TimeZone::UTC)
    );
}
