use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use time::UtcOffset;

use super::super::zone::{footer_offset, resolve};

fn tzif(footer: &str) -> Vec<u8> {
    let mut data = b"TZif2".to_vec();
    data.extend_from_slice(&[0; 40]);
    data.extend_from_slice(format!("\n{footer}\n").as_bytes());
    data
}

fn hours(value: i8) -> UtcOffset {
    UtcOffset::from_hms(value, 0, 0).expect("offset")
}

fn tz(name: &str) -> OsString {
    OsString::from(name)
}

#[test]
fn footer_rules_with_a_fixed_offset_resolve() {
    assert_eq!(footer_offset(&tzif("KST-9")), Some(hours(9)));
    assert_eq!(footer_offset(&tzif("UTC0")), Some(UtcOffset::UTC));
    assert_eq!(
        footer_offset(&tzif("<+0530>-5:30")),
        UtcOffset::from_hms(5, 30, 0).ok()
    );
    assert_eq!(footer_offset(&tzif("<-03>3")), Some(hours(-3)));
    assert_eq!(footer_offset(&tzif("EST5EDT,M3.2.0,M11.1.0")), None);
    assert_eq!(footer_offset(b"TZif\0junk\nKST-9\n"), None);
    assert_eq!(footer_offset(b"not a zone file"), None);
}

#[test]
fn named_zones_resolve_without_reading_files() {
    let empty: [&str; 0] = [];
    let missing = Path::new("/nonexistent/localtime");
    assert_eq!(
        resolve(Some(tz("Asia/Seoul")), missing, &empty),
        Ok(hours(9))
    );
    assert_eq!(
        resolve(Some(tz(":Asia/Seoul")), missing, &empty),
        Ok(hours(9))
    );
    assert_eq!(
        resolve(Some(tz("UTC")), missing, &empty),
        Ok(UtcOffset::UTC)
    );
    assert_eq!(
        resolve(Some(tz("Etc/UTC")), missing, &empty),
        Ok(UtcOffset::UTC)
    );
    assert_eq!(resolve(Some(tz("")), missing, &empty), Ok(UtcOffset::UTC));
    assert!(resolve(Some(tz("Mars/Base")), missing, &empty).is_err());
}

#[test]
fn zone_files_and_localtime_resolve_from_their_footer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let zones = dir.path().join("zoneinfo");
    fs::create_dir_all(zones.join("Asia")).expect("zone dir");
    fs::write(zones.join("Asia/Kolkata"), tzif("IST-5:30")).expect("zone file");
    let prefix = format!("{}/", zones.display());
    let dirs = [prefix.as_str()];
    let missing = dir.path().join("missing");
    assert_eq!(
        resolve(Some(tz("Asia/Kolkata")), &missing, &dirs),
        Ok(UtcOffset::from_hms(5, 30, 0).expect("offset"))
    );
    let localtime = dir.path().join("localtime");
    symlink("../usr/share/zoneinfo/Asia/Seoul", &localtime).expect("symlink");
    assert_eq!(resolve(None, &localtime, &dirs), Ok(hours(9)));
    assert_eq!(resolve(None, &missing, &dirs), Ok(UtcOffset::UTC));
    let plain = dir.path().join("plain");
    fs::write(&plain, tzif("EST5EDT,M3.2.0,M11.1.0")).expect("localtime file");
    assert!(resolve(None, &plain, &dirs).is_err());
}

#[test]
fn footer_offset_fields_are_unsigned_digits() {
    for footer in [
        "ABC--5",
        "ABC-+5",
        "ABC+-5",
        "ABC5:-30",
        "ABC5:+30",
        "ABC5:30:-1",
        "<+05>+-5",
    ] {
        assert_eq!(footer_offset(&tzif(footer)), None, "{footer}");
    }
}

fn sized(total: usize) -> Vec<u8> {
    let footer = b"\nKST-9\n";
    let mut data = b"TZif2".to_vec();
    data.resize(total - footer.len(), 0);
    data.extend_from_slice(footer);
    data
}

#[test]
fn zone_files_over_ten_mebibytes_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let prefix = format!("{}/", dir.path().display());
    let dirs = [prefix.as_str()];
    let missing = dir.path().join("missing");
    fs::write(dir.path().join("Limit"), sized(10 << 20)).expect("zone file");
    fs::write(dir.path().join("Over"), sized((10 << 20) + 1)).expect("zone file");
    assert_eq!(resolve(Some(tz("Limit")), &missing, &dirs), Ok(hours(9)));
    assert!(resolve(Some(tz("Over")), &missing, &dirs).is_err());
    assert_eq!(
        resolve(None, &dir.path().join("Over"), &dirs),
        Ok(UtcOffset::UTC)
    );
}

#[test]
fn zone_paths_that_are_not_regular_files_are_refused_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("Fifo");
    let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
    assert!(made.success());
    let prefix = format!("{}/", dir.path().display());
    let dirs = [prefix.as_str()];
    let missing = dir.path().join("missing");
    assert!(resolve(Some(tz("Fifo")), &missing, &dirs).is_err());
    assert!(resolve(Some(fifo.clone().into_os_string()), &missing, &dirs).is_err());
    assert!(resolve(Some(tz("/dev/zero")), &missing, &dirs).is_err());
    assert_eq!(resolve(None, &fifo, &dirs), Ok(UtcOffset::UTC));
}

#[test]
fn zone_names_that_are_symlinks_are_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let prefix = format!("{}/", dir.path().display());
    let dirs = [prefix.as_str()];
    let missing = dir.path().join("missing");
    fs::write(dir.path().join("Target"), tzif("KST-9")).expect("zone file");
    symlink("Target", dir.path().join("Linked")).expect("symlink");
    assert_eq!(resolve(Some(tz("Linked")), &missing, &dirs), Ok(hours(9)));
    let localtime = dir.path().join("localtime");
    symlink(dir.path().join("Target"), &localtime).expect("symlink");
    assert_eq!(resolve(None, &localtime, &dirs), Ok(hours(9)));
}

#[test]
fn a_zone_file_that_is_not_tzif_moves_on_to_the_next_directory_like_go() {
    let root = tempfile::tempdir().expect("tempdir");
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir_all(first.join("Test")).expect("first dir");
    fs::create_dir_all(second.join("Test")).expect("second dir");
    fs::write(first.join("Test/Zone"), b"garbage").expect("garbage zone");
    fs::write(second.join("Test/Zone"), tzif("KST-9")).expect("valid zone");
    let dirs = [
        format!("{}/", first.display()),
        format!("{}/", second.display()),
    ];
    let dirs: Vec<&str> = dirs.iter().map(String::as_str).collect();
    assert_eq!(
        resolve(Some(tz("Test/Zone")), Path::new("/nonexistent"), &dirs),
        Ok(hours(9))
    );
}

#[test]
fn a_tzif_zone_without_a_fixed_offset_in_the_first_directory_still_wins_like_go() {
    let root = tempfile::tempdir().expect("tempdir");
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir_all(first.join("Test")).expect("first dir");
    fs::create_dir_all(second.join("Test")).expect("second dir");
    fs::write(first.join("Test/Zone"), tzif("EST5EDT,M3.2.0,M11.1.0")).expect("dst zone");
    fs::write(second.join("Test/Zone"), tzif("KST-9")).expect("fixed zone");
    let dirs = [
        format!("{}/", first.display()),
        format!("{}/", second.display()),
    ];
    let dirs: Vec<&str> = dirs.iter().map(String::as_str).collect();
    assert!(resolve(Some(tz("Test/Zone")), Path::new("/nonexistent"), &dirs).is_err());
}
