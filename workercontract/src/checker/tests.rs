use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use rustix::fs::{CWD, FileType, Mode, mknodat};
use tempfile::TempDir;

use super::ProfileFileChecker;
use crate::profile::{ProfileFileErrorCode, load_profile_from};
use crate::tests::{CHATBOT, at, valid_profile_path, valid_profile_text, write_file};
use crate::{PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV, ProfileFileStatus, load_profile_file};

fn copy() -> (TempDir, std::path::PathBuf, ProfileFileChecker) {
    let dir = TempDir::new().unwrap();
    let path = write_file(&dir, "profile.json", valid_profile_text());
    let loaded = load_profile_file(&path, CHATBOT).unwrap();
    let checker = ProfileFileChecker::new(&loaded, at(100_000));
    (dir, path, checker)
}

fn failed(code: ProfileFileErrorCode, millis: u64) -> ProfileFileStatus {
    ProfileFileStatus {
        matches: false,
        checked_at_epoch_ms: millis,
        error_code: Some(code),
    }
}

#[test]
fn regular_content_changes_are_reported_and_recover() {
    let (_dir, path, checker) = copy();
    let matching = ProfileFileStatus {
        matches: true,
        checked_at_epoch_ms: 100_000,
        error_code: None,
    };
    assert_eq!(checker.status(), matching);
    fs::write(&path, format!("{} ", valid_profile_text())).unwrap();
    assert_eq!(
        checker.check(at(101_000)),
        failed(ProfileFileErrorCode::Changed, 101_000)
    );
    fs::write(&path, "").unwrap();
    assert_eq!(
        checker.check(at(102_000)),
        failed(ProfileFileErrorCode::Changed, 102_000)
    );
    fs::write(&path, valid_profile_text()).unwrap();
    assert!(checker.check(at(103_000)).matches);
    assert_eq!(checker.status().checked_at_epoch_ms, 103_000);
}

#[test]
fn replacements_by_other_file_types_are_type_invalid() {
    let (dir, path, checker) = copy();
    fs::remove_file(&path).unwrap();
    assert_eq!(
        checker.check(at(1)),
        failed(ProfileFileErrorCode::Missing, 1)
    );
    symlink(valid_profile_path(), &path).unwrap();
    assert_eq!(
        checker.check(at(2)),
        failed(ProfileFileErrorCode::TypeInvalid, 2)
    );
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        checker.check(at(3)),
        failed(ProfileFileErrorCode::TypeInvalid, 3)
    );
    fs::remove_dir(&path).unwrap();
    mknodat(CWD, &path, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    assert_eq!(
        checker.check(at(4)),
        failed(ProfileFileErrorCode::TypeInvalid, 4)
    );
    fs::remove_file(&path).unwrap();
    fs::write(&path, valid_profile_text()).unwrap();
    assert!(checker.check(at(5)).matches);
    drop(dir);
    assert_eq!(
        checker.check(at(6)),
        failed(ProfileFileErrorCode::Missing, 6)
    );
}

#[test]
fn unopenable_paths_are_unreadable() {
    let dir = TempDir::new().unwrap();
    let blocker = write_file(&dir, "plain", "x");
    let loaded = load_profile_file(valid_profile_path(), CHATBOT).unwrap();
    let source = blocker.join("profile.json").to_string_lossy().into_owned();
    let release = valid_profile_path().to_string_lossy().into_owned();
    let lookup = |name: &str| match name {
        PROFILE_FILE_ENV => Some(release.clone().into()),
        PROFILE_SOURCE_FILE_ENV => Some(source.clone().into()),
        _ => None,
    };
    let observed = load_profile_from(CHATBOT, &lookup).unwrap();
    assert_eq!(observed.hash(), loaded.hash());
    assert_eq!(
        ProfileFileChecker::new(&observed, at(7)).status(),
        failed(ProfileFileErrorCode::Unreadable, 7)
    );
}

#[test]
fn a_desired_source_is_compared_at_creation() {
    let dir = TempDir::new().unwrap();
    let source = write_file(&dir, "desired.json", valid_profile_text());
    let release = valid_profile_path().to_string_lossy().into_owned();
    let desired = source.to_string_lossy().into_owned();
    let lookup = |name: &str| match name {
        PROFILE_FILE_ENV => Some(release.clone().into()),
        PROFILE_SOURCE_FILE_ENV => Some(desired.clone().into()),
        _ => None,
    };
    let loaded = load_profile_from(CHATBOT, &lookup).unwrap();
    assert!(ProfileFileChecker::new(&loaded, at(1)).status().matches);
    fs::write(&source, "a different, undecodable desired profile").unwrap();
    assert_eq!(
        ProfileFileChecker::new(&loaded, at(2)).status(),
        failed(ProfileFileErrorCode::Changed, 2)
    );
    fs::remove_file(&source).unwrap();
    assert_eq!(
        ProfileFileChecker::new(&loaded, at(3)).status(),
        failed(ProfileFileErrorCode::Missing, 3)
    );
}

#[tokio::test(start_paused = true)]
async fn run_waits_one_interval_before_each_check() {
    let (_dir, path, checker) = copy();
    let checker = Arc::new(checker);
    fs::write(&path, "changed").unwrap();
    let running = tokio::spawn({
        let checker = Arc::clone(&checker);
        async move { checker.run().await }
    });
    tokio::time::sleep(Duration::from_secs(59)).await;
    assert!(checker.status().matches);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        checker.status().error_code,
        Some(ProfileFileErrorCode::Changed)
    );
    running.abort();
}
