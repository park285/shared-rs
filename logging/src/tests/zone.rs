use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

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
