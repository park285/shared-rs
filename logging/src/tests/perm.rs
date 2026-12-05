use std::fs::{self, DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;

use super::super::perm::{PermError, ensure_dir, ensure_file, set_mode};

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .expect("meta")
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn directories_are_created_and_repaired_to_0750_keeping_setgid() {
    let root = tempfile::tempdir().expect("tempdir");
    let fresh = root.path().join("a/b");
    ensure_dir(&fresh).expect("create");
    assert_eq!(mode(&fresh), 0o750);
    let loose = root.path().join("loose");
    DirBuilder::new().mode(0o700).create(&loose).expect("dir");
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o2777)).expect("chmod");
    ensure_dir(&loose).expect("repair");
    assert_eq!(mode(&loose), 0o2750);
}

#[test]
fn inaccessible_files_and_directories_are_repaired_through_their_handle() {
    let root = tempfile::tempdir().expect("tempdir");
    let file = root.path().join("bot.log");
    File::create(&file).expect("file");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).expect("chmod");
    ensure_file(&file).expect("repair file");
    assert_eq!(mode(&file), 0o640);
    let dir = root.path().join("logs");
    DirBuilder::new().mode(0o700).create(&dir).expect("dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).expect("chmod");
    ensure_dir(&dir).expect("repair dir");
    assert_eq!(mode(&dir), 0o750);
}

#[test]
fn directories_reject_symlinks_and_files() {
    let root = tempfile::tempdir().expect("tempdir");
    let link = root.path().join("link");
    symlink(root.path(), &link).expect("symlink");
    assert!(matches!(ensure_dir(&link), Err(PermError::Symlink)));
    let file = root.path().join("file");
    File::create(&file).expect("file");
    assert!(matches!(ensure_dir(&file), Err(PermError::NotDirectory)));
}

#[test]
fn log_files_are_created_and_repaired_to_exactly_0640() {
    let root = tempfile::tempdir().expect("tempdir");
    let fresh = root.path().join("bot.log");
    ensure_file(&fresh).expect("create");
    assert_eq!(mode(&fresh), 0o640);
    for start in [0o600, 0o4640, 0o666] {
        fs::set_permissions(&fresh, fs::Permissions::from_mode(start)).expect("chmod");
        ensure_file(&fresh).expect("repair");
        assert_eq!(mode(&fresh), 0o640, "from {start:o}");
    }
}

#[test]
fn log_files_reject_symlinks_directories_and_special_files() {
    let root = tempfile::tempdir().expect("tempdir");
    let target = root.path().join("target");
    File::create(&target).expect("file");
    let link = root.path().join("link.log");
    symlink(&target, &link).expect("symlink");
    assert!(matches!(ensure_file(&link), Err(PermError::Symlink)));
    assert!(matches!(
        ensure_file(root.path()),
        Err(PermError::Directory)
    ));
    let socket = root.path().join("socket.log");
    let _listener = UnixListener::bind(&socket).expect("socket");
    assert!(matches!(ensure_file(&socket), Err(PermError::NotRegular)));
}

#[test]
fn a_path_swapped_for_a_symlink_is_not_followed_by_chmod() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("bot.log");
    File::create(&path).expect("file");
    let observed = fs::symlink_metadata(&path).expect("meta");
    let victim = root.path().join("victim");
    File::create(&victim).expect("victim");
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o600)).expect("chmod");
    fs::remove_file(&path).expect("remove");
    symlink(&victim, &path).expect("symlink");
    assert!(matches!(
        set_mode(&path, &observed, 0o640),
        Err(PermError::Changed)
    ));
    assert_eq!(mode(&victim), 0o600);
}
