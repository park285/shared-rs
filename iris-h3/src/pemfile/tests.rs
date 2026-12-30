use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::{MAX_PEM_BYTES, read};

#[test]
fn reads_regular_files_and_symlinks_to_them() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("ca.pem");
    std::fs::write(&path, b"pem").expect("write");
    let link = directory.path().join("live.pem");
    std::os::unix::fs::symlink(&path, &link).expect("symlink");
    assert_eq!(read(&path).expect("regular"), b"pem");
    assert_eq!(read(&link).expect("symlink"), b"pem");
}

#[cfg(feature = "server")]
mod keys {
    use std::fs::Permissions;
    use std::io::ErrorKind;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use super::super::{KeyFileAccess, MAX_PEM_BYTES, read_key};

    fn key(directory: &Path) -> PathBuf {
        let path = directory.join("test.key");
        std::fs::write(&path, b"synthetic").expect("write key");
        path
    }

    fn outcome(path: &Path, access: KeyFileAccess) -> Result<Vec<u8>, ErrorKind> {
        read_key(path, access)
            .map(|bytes| bytes.to_vec())
            .map_err(|error| error.kind())
    }

    #[test]
    fn key_files_enforce_private_permissions() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = key(directory.path());
        for (access, allowed, denied) in [
            (
                KeyFileAccess::GroupReadable,
                [0o400, 0o600, 0o440, 0o640].as_slice(),
                [0o644, 0o444, 0o620, 0o602, 0o660, 0o700, 0o4600, 0o2600].as_slice(),
            ),
            (
                KeyFileAccess::OwnerOnly,
                [0o400, 0o600].as_slice(),
                [0o440, 0o640, 0o644, 0o604, 0o700].as_slice(),
            ),
        ] {
            for mode in allowed {
                std::fs::set_permissions(&path, Permissions::from_mode(*mode)).expect("chmod");
                assert_eq!(
                    outcome(&path, access),
                    Ok(b"synthetic".to_vec()),
                    "{mode:o}"
                );
            }
            for mode in denied {
                std::fs::set_permissions(&path, Permissions::from_mode(*mode)).expect("chmod");
                let refused = Err(ErrorKind::PermissionDenied);
                assert_eq!(outcome(&path, access), refused, "{access:?} {mode:o}");
            }
        }
    }

    #[test]
    fn only_group_readable_access_follows_a_linked_key() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = key(directory.path());
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).expect("chmod");
        let link = directory.path().join("live.key");
        symlink(&path, &link).expect("symlink");
        assert_eq!(
            outcome(&link, KeyFileAccess::GroupReadable),
            Ok(b"synthetic".to_vec())
        );
        assert_eq!(
            outcome(&link, KeyFileAccess::OwnerOnly),
            Err(ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn key_problems_keep_distinct_error_kinds() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = key(directory.path());
        std::fs::write(&path, vec![b'a'; MAX_PEM_BYTES + 1]).expect("write");
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).expect("chmod");
        for access in [KeyFileAccess::GroupReadable, KeyFileAccess::OwnerOnly] {
            assert_eq!(outcome(&path, access), Err(ErrorKind::FileTooLarge));
            assert_eq!(
                outcome(&directory.path().join("absent"), access),
                Err(ErrorKind::NotFound)
            );
            assert_eq!(
                outcome(directory.path(), access),
                Err(ErrorKind::InvalidInput)
            );
        }
    }
}

#[test]
fn refuses_a_fifo_without_blocking() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("ca.pem");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &path,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .expect("mkfifo");
    let started = Instant::now();
    let error = read(&path).expect_err("fifo");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn refuses_files_over_the_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("ca.pem");
    let limit = MAX_PEM_BYTES;
    std::fs::write(&path, vec![b'a'; limit]).expect("write");
    assert_eq!(read(&path).expect("at limit").len(), limit);
    std::fs::write(&path, vec![b'a'; limit + 1]).expect("write");
    assert_eq!(
        read(&path).expect_err("over").kind(),
        ErrorKind::FileTooLarge
    );
}
