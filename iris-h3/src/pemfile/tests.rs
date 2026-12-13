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

#[test]
fn key_files_enforce_private_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.key");
    std::fs::write(&path, b"synthetic").unwrap();
    for allowed in [0o400, 0o600, 0o440, 0o640] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(allowed)).unwrap();
        assert_eq!(super::read_key(&path).unwrap().as_slice(), b"synthetic");
    }
    for denied in [0o644, 0o444, 0o620, 0o602, 0o660, 0o700, 0o4600, 0o2600] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(denied)).unwrap();
        assert_eq!(
            super::read_key(&path).unwrap_err().kind(),
            ErrorKind::PermissionDenied,
            "mode {denied:o}"
        );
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
