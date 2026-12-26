use std::fs::{self, File};
use std::io::{Read, Write};
use std::num::NonZeroU64;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use jiff::Timestamp;

use super::super::archive::move_and_prune;
use super::super::backup::Names;
use super::super::maintenance::{Plan, compress};
use super::clock;

fn stamp(ago: Duration) -> String {
    let ts = Timestamp::try_from(clock() - ago).expect("timestamp");
    Names::of("bot.log").backup(ts)
}

fn plan(dir: &Path, max_backups: u64, compress: bool) -> Plan {
    Plan {
        path: dir.join("bot.log"),
        max_backups: NonZeroU64::new(max_backups).expect("nonzero backup limit"),
        max_age_days: NonZeroU64::MIN,
        compress,
        clock: std::sync::Arc::new(clock as fn() -> std::time::SystemTime),
    }
}

fn touch(path: &Path, body: &str, mode: u32) {
    let mut file = File::create(path).expect("create");
    file.write_all(body.as_bytes()).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("meta").permissions().mode() & 0o7777
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect();
    names.sort();
    names
}

const HOUR: Duration = Duration::from_hours(1);

fn seed(dir: &Path) -> [String; 4] {
    let recent = stamp(HOUR);
    let middle = stamp(2 * HOUR);
    let older = stamp(3 * HOUR);
    let stale = stamp(48 * HOUR);
    for (name, body) in [
        ("bot.log".to_owned(), "active"),
        (recent.clone(), "recent"),
        (middle.clone(), "middle"),
        (format!("{middle}.gz"), "partial"),
        (older.clone(), "older"),
        (format!("{stale}.gz"), "stale"),
        ("bot-garbage.log".to_owned(), "garbage"),
        ("other-2023-11-14T21-13-20.000.log".to_owned(), "other"),
    ] {
        touch(&dir.join(name), body, 0o640);
    }
    [recent, middle, older, stale]
}

#[test]
fn mill_keeps_the_newest_distinct_backups_within_age_like_lumberjack() {
    let dir = tempfile::tempdir().expect("tempdir");
    let [recent, middle, _, _] = seed(dir.path());
    plan(dir.path(), 2, false).mill().expect("mill");
    let mut expected = vec![
        "bot-garbage.log".to_owned(),
        "bot.log".to_owned(),
        recent,
        middle.clone(),
        format!("{middle}.gz"),
        "other-2023-11-14T21-13-20.000.log".to_owned(),
    ];
    expected.sort();
    assert_eq!(names(dir.path()), expected);
}

#[test]
fn a_gz_log_and_its_compressed_backup_count_as_one_rotation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let plan = Plan {
        path: dir.path().join("bot.gz"),
        ..plan(dir.path(), 2, false)
    };
    let backup = |ago| {
        plan.names()
            .backup(Timestamp::try_from(clock() - ago).unwrap())
    };
    let recent = backup(HOUR);
    let compressed = format!("{recent}.gz");
    let previous = backup(2 * HOUR);
    let surplus = backup(3 * HOUR);
    for name in [&recent, &compressed, &previous, &surplus] {
        touch(&dir.path().join(name), "backup", 0o640);
    }
    plan.mill().expect("mill");
    assert_eq!(names(dir.path()), [previous, recent, compressed]);
}

#[test]
fn a_gz_rotation_at_the_retention_limit_recovers_after_compression_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let plan = Plan {
        path: dir.path().join("bot.gz"),
        ..plan(dir.path(), 2, true)
    };
    let backup = |ago| {
        plan.names()
            .backup(Timestamp::try_from(clock() - ago).unwrap())
    };
    let recent = backup(HOUR);
    let previous = backup(2 * HOUR);
    let surplus = backup(3 * HOUR);
    let packed = format!("{recent}.gz");
    let blocked = format!("{previous}.gz");
    let archive = dir.path().join("archive");
    for (name, body) in [
        (&recent, "recent"),
        (&packed, "partial"),
        (&previous, "previous"),
        (&surplus, "surplus"),
    ] {
        touch(&dir.path().join(name), body, 0o640);
    }
    fs::create_dir(dir.path().join(&blocked)).unwrap();
    assert_eq!(plan.mill().unwrap_err().kind(), std::io::ErrorKind::Other);
    move_and_prune(&plan).expect("archive completed rotation");
    assert_eq!(names(&archive), [packed.as_str()]);
    assert_eq!(
        fs::read_to_string(dir.path().join(&previous)).unwrap(),
        "previous"
    );
    assert!(!dir.path().join(&surplus).exists());

    fs::remove_dir(dir.path().join(&blocked)).unwrap();
    plan.run_once();
    assert_eq!(names(dir.path()), ["archive"]);
    assert_eq!(names(&archive), [blocked.as_str(), packed.as_str()]);
    for (name, expected) in [(blocked, "previous"), (packed, "recent")] {
        let mut text = String::new();
        GzDecoder::new(File::open(archive.join(name)).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, expected);
    }
}

#[test]
fn mill_compresses_kept_backups_and_replaces_partial_archives() {
    let dir = tempfile::tempdir().expect("tempdir");
    let [recent, middle, _, _] = seed(dir.path());
    plan(dir.path(), 2, true).mill().expect("mill");
    let mut expected = vec![
        "bot-garbage.log".to_owned(),
        "bot.log".to_owned(),
        format!("{recent}.gz"),
        format!("{middle}.gz"),
        "other-2023-11-14T21-13-20.000.log".to_owned(),
    ];
    expected.sort();
    assert_eq!(names(dir.path()), expected);
    let mut text = String::new();
    GzDecoder::new(File::open(dir.path().join(format!("{middle}.gz"))).expect("open"))
        .read_to_string(&mut text)
        .expect("gzip");
    assert_eq!(text, "middle");
}

#[test]
fn compression_keeps_the_mode_and_removes_the_source() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("bot-2023-11-14T22-13-20.000.log");
    touch(&source, "payload\n", 0o600);
    compress(&source).expect("compress");
    assert!(!source.exists());
    let packed = PathBuf::from(format!("{}.gz", source.display()));
    assert_eq!(mode(&packed), 0o600);
}

#[test]
fn archive_moves_finished_backups_and_prunes_by_count_and_age() {
    let dir = tempfile::tempdir().expect("tempdir");
    let archive = dir.path().join("archive");
    fs::create_dir(&archive).expect("archive");
    let done = format!("{}.gz", stamp(HOUR));
    let busy = stamp(2 * HOUR);
    let linked = format!("{}.gz", stamp(3 * HOUR));
    touch(&dir.path().join(&done), "done", 0o600);
    touch(&dir.path().join(&busy), "busy", 0o640);
    touch(&dir.path().join(format!("{busy}.gz")), "busy", 0o640);
    let outside = tempfile::tempdir().expect("tempdir");
    let target = outside.path().join("target.log.gz");
    touch(&target, "target", 0o600);
    symlink(&target, dir.path().join(&linked)).expect("symlink");
    touch(&dir.path().join("bot-garbage.log.gz"), "garbage", 0o640);
    let kept = format!("{}.gz", stamp(5 * HOUR));
    let surplus = format!("{}.gz", stamp(6 * HOUR));
    let stale = format!("{}.gz", stamp(72 * HOUR));
    for name in [&kept, &surplus, &stale] {
        touch(&archive.join(name), "old", 0o640);
    }
    move_and_prune(&plan(dir.path(), 2, true)).expect("archive");
    let mut expected = vec!["archive".to_owned(), busy.clone(), format!("{busy}.gz")];
    expected.sort();
    assert_eq!(names(dir.path()), expected);
    let mut archived = vec!["bot-garbage.log.gz".to_owned(), done.clone(), kept];
    archived.sort();
    assert_eq!(names(&archive), archived);
    assert_eq!(mode(&archive.join(&done)), 0o640);
    assert_eq!(fs::read_to_string(&target).expect("target"), "target");
    assert_eq!(mode(&target), 0o600);
}

#[test]
fn age_pruning_keeps_the_cutoff_and_removes_older_files_below_the_count_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let archive = dir.path().join("archive");
    fs::create_dir(&archive).expect("archive");
    let cutoff = stamp(24 * HOUR);
    let expired = stamp(24 * HOUR + Duration::from_millis(1));
    for name in [&cutoff, &expired] {
        touch(&dir.path().join(name), "backup", 0o640);
        touch(&archive.join(format!("{name}.gz")), "archived", 0o640);
    }
    let plan = plan(dir.path(), 5, false);
    plan.mill().expect("mill");
    move_and_prune(&plan).expect("archive");
    assert_eq!(names(dir.path()), ["archive", cutoff.as_str()]);
    assert_eq!(names(&archive), [format!("{cutoff}.gz")]);
}

#[test]
fn age_limits_beyond_the_calendar_keep_every_backup_without_panicking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let archive = dir.path().join("archive");
    fs::create_dir(&archive).expect("archive");
    let old = format!("{}.gz", stamp(Duration::from_hours(24 * 400)));
    touch(&archive.join(&old), "old", 0o640);
    let [recent, middle, older, stale] = seed(dir.path());
    for days in [110_000, 5_000_000, u64::from(u32::MAX) + 1, u64::MAX] {
        let unbounded = Plan {
            max_age_days: NonZeroU64::new(days).expect("nonzero age limit"),
            ..plan(dir.path(), 10, false)
        };
        assert_eq!(unbounded.cutoff().is_some(), days == 110_000, "days {days}");
        unbounded.mill().expect("mill");
        move_and_prune(&unbounded).expect("archive");
    }
    let names = names(dir.path());
    for kept in [recent, middle, older] {
        assert!(names.contains(&kept), "{kept} removed from {names:?}");
    }
    assert!(archive.join(old).exists());
    assert!(archive.join(format!("{stale}.gz")).exists());
}

#[test]
fn a_bare_log_file_name_is_maintained_in_the_current_directory() {
    let bare = Plan {
        path: PathBuf::from("bot.log"),
        ..plan(Path::new("/tmp"), 1, false)
    };
    assert_eq!(bare.dir(), Path::new("."));
}

#[test]
fn the_age_cutoff_follows_the_clock() {
    let cutoff = plan(Path::new("/tmp"), 1, false).cutoff().expect("cutoff");
    assert_eq!(
        cutoff,
        Timestamp::try_from(clock() - Duration::from_hours(24)).expect("timestamp")
    );
}
