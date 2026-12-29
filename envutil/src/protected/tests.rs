use std::fs::{self, Permissions};
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use tempfile::TempDir;

use super::{FileAccess, read_protected};
use crate::{ReadError, SecretProblem};

const LIMIT: u64 = 8;

fn problem(path: &Path, access: FileAccess) -> Option<SecretProblem> {
    match read_protected(path, LIMIT, access) {
        Ok(_) => None,
        Err(ReadError::Refused(problem)) => Some(problem),
        Err(error) => panic!("unexpected error: {error:?}"),
    }
}

#[test]
fn each_access_level_accepts_only_its_own_modes() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("credential");
    fs::write(&path, "{}").expect("write");
    for (mode, group_readable, owner_only) in [
        (0o400, true, true),
        (0o600, true, true),
        (0o440, true, false),
        (0o640, true, false),
        (0o644, false, false),
        (0o660, false, false),
        (0o700, false, false),
        (0o4600, false, false),
    ] {
        fs::set_permissions(&path, Permissions::from_mode(mode)).expect("chmod");
        let refused = Some(SecretProblem::Permissions { mode });
        for (access, accepted) in [
            (FileAccess::Unrestricted, true),
            (FileAccess::GroupReadable, group_readable),
            (FileAccess::OwnerOnly, owner_only),
        ] {
            let expected = if accepted { None } else { refused };
            assert_eq!(problem(&path, access), expected, "{mode:o} {access:?}");
        }
    }
}

#[test]
fn only_unrestricted_reads_follow_symlinks() {
    let dir = TempDir::new().expect("dir");
    let target = dir.path().join("target");
    fs::write(&target, "{}").expect("write");
    fs::set_permissions(&target, Permissions::from_mode(0o600)).expect("chmod");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("symlink");
    assert_eq!(problem(&link, FileAccess::Unrestricted), None);
    for access in [FileAccess::GroupReadable, FileAccess::OwnerOnly] {
        assert_eq!(problem(&link, access), Some(SecretProblem::Symlink));
    }
}

#[test]
fn every_access_level_bounds_the_file_and_keeps_io_errors() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("credential");
    fs::write(&path, "12345678").expect("write");
    fs::set_permissions(&path, Permissions::from_mode(0o600)).expect("chmod");
    let large = dir.path().join("large");
    fs::write(&large, "123456789").expect("write");
    fs::set_permissions(&large, Permissions::from_mode(0o600)).expect("chmod");
    for access in [
        FileAccess::Unrestricted,
        FileAccess::GroupReadable,
        FileAccess::OwnerOnly,
    ] {
        let bytes = read_protected(&path, LIMIT, access).expect("read");
        assert_eq!(bytes.as_slice(), b"12345678");
        assert_eq!(
            problem(&large, access),
            Some(SecretProblem::TooLarge { limit: LIMIT })
        );
        assert_eq!(problem(dir.path(), access), Some(SecretProblem::NotRegular));
        assert!(matches!(
            read_protected(&dir.path().join("missing"), LIMIT, access),
            Err(ReadError::Io { source, .. }) if source.kind() == ErrorKind::NotFound
        ));
    }
}
