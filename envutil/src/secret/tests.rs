use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rustix::fs::{CWD, FileType, Mode, mknodat};
use tempfile::TempDir;

use super::SecretString;
use crate::{Env, Error, SecretProblem};

const SECRET: &str = "s3cret-value";

fn secret_file(dir: &TempDir, name: &str, content: &str, mode: u32) -> String {
    let path = dir.path().join(name);
    fs::write(&path, content).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod");
    path.to_str().expect("utf-8 path").to_owned()
}

fn read_secret(path: &str) -> Result<String, Error> {
    Env::from_pairs([("TOKEN_FILE", path)])
        .secret("TOKEN")
        .map(|value| value.expect("TOKEN_FILE is set").expose().to_owned())
}

fn problem_of(path: &str) -> SecretProblem {
    match read_secret(path).expect_err("refused") {
        Error::Secret { problem, .. } => problem,
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn secret_string_redacts_debug() {
    let secret = SecretString::new("top-secret-token".to_owned());
    let empty = SecretString::new(String::new());
    assert_eq!(format!("{secret:?}"), "[REDACTED]");
    assert_eq!(secret.expose(), "top-secret-token");
    assert!(!secret.is_empty());
    assert!(empty.is_empty());
}

#[test]
fn owner_and_group_read_only_files_are_read_and_trimmed() {
    let dir = TempDir::new().expect("dir");
    let read_write = secret_file(&dir, "rw", &format!(" \t{SECRET}\r\n "), 0o600);
    let read_only = secret_file(&dir, "ro", SECRET, 0o400);
    let shared_writable = secret_file(&dir, "group_rw", &format!(" {SECRET}\n"), 0o640);
    let shared_readonly = secret_file(&dir, "group_ro", SECRET, 0o440);
    assert_eq!(
        [
            read_secret(&read_write).expect("rw"),
            read_secret(&read_only).expect("ro"),
            read_secret(&shared_writable).expect("group_rw"),
            read_secret(&shared_readonly).expect("group_ro"),
        ],
        [
            SECRET.to_owned(),
            SECRET.to_owned(),
            SECRET.to_owned(),
            SECRET.to_owned(),
        ]
    );
}

#[test]
fn group_write_exec_other_and_special_mode_bits_are_refused() {
    let dir = TempDir::new().expect("dir");
    let modes = [
        0o644, 0o700, 0o660, 0o650, 0o610, 0o604, 0o602, 0o601, 0o4600, 0o2600, 0o1600, 0o4640,
        0o2640, 0o1640,
    ];
    for mode in modes {
        let path = secret_file(&dir, &format!("m_{mode:o}"), SECRET, mode);
        let err = read_secret(&path).expect_err("refused");
        assert!(!err.to_string().contains(SECRET), "{err}");
        assert!(
            matches!(
                err,
                Error::Secret {
                    problem: SecretProblem::Permissions { .. },
                    ..
                }
            ),
            "mode {mode:o} produced {err:?}"
        );
    }
    let write_only = secret_file(&dir, "m_200", SECRET, 0o200);
    let err = read_secret(&write_only).expect_err("write-only refused");
    assert!(!err.to_string().contains(SECRET), "{err}");
    assert!(matches!(
        err,
        Error::Io { .. }
            | Error::Secret {
                problem: SecretProblem::Permissions { .. },
                ..
            }
    ));
}

#[test]
fn symlinks_directories_and_non_regular_files_are_refused() {
    let dir = TempDir::new().expect("dir");
    let target = secret_file(&dir, "target", SECRET, 0o600);
    let link = dir.path().join("link");
    symlink(&target, &link).expect("symlink");
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).expect("mkdir");
    let blank = secret_file(&dir, "blank", " \n\t ", 0o600);
    assert_eq!(
        [
            problem_of(link.to_str().expect("path")),
            problem_of(sub.to_str().expect("path")),
            problem_of(&blank),
        ],
        [
            SecretProblem::Symlink,
            SecretProblem::NotRegular,
            SecretProblem::Empty,
        ]
    );
}

#[test]
fn fifos_and_devices_are_refused_without_blocking() {
    let dir = TempDir::new().expect("dir");
    let fifo = dir.path().join("fifo.secret");
    mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o600), 0).expect("mkfifo");
    let fifo_str = fifo.to_str().expect("path").to_owned();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let outcomes = [problem_of("/dev/zero"), problem_of(&fifo_str)];
        sender.send(outcomes).expect("send");
    });
    let outcomes = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("secret open returned");
    assert_eq!(
        outcomes,
        [SecretProblem::NotRegular, SecretProblem::NotRegular]
    );
}

#[test]
fn missing_file_keeps_io_error_source() {
    let missing = Path::new("/nonexistent/secret");
    let error = read_secret(missing.to_str().expect("path")).expect_err("missing");
    let kind = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(kind, Some(std::io::ErrorKind::NotFound));
}

#[test]
fn non_utf8_and_oversized_files_are_refused() {
    let dir = TempDir::new().expect("dir");
    let binary = dir.path().join("binary");
    fs::write(&binary, [0xff, 0xfe]).expect("write");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o600)).expect("chmod");
    let big = secret_file(&dir, "big", &"a".repeat(64 * 1024 + 1), 0o600);
    assert_eq!(
        [problem_of(binary.to_str().expect("path")), problem_of(&big),],
        [
            SecretProblem::NotUtf8,
            SecretProblem::TooLarge { limit: 64 * 1024 },
        ]
    );
}

#[test]
fn non_utf8_secret_file_path_is_supported() {
    let dir = TempDir::new().expect("dir");
    let mut raw_name = dir.path().as_os_str().to_os_string();
    raw_name.push("/");
    let mut bytes = raw_name.into_vec();
    bytes.extend_from_slice(&[b's', b'e', b'c', 0xff]);
    let path = OsString::from_vec(bytes);
    fs::write(&path, format!(" {SECRET}\n")).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod");
    let env = Env::from_pairs([(OsString::from("TOKEN_FILE"), path)]);
    let secret = env.secret("TOKEN").expect("read").expect("present");
    assert_eq!(secret.expose(), SECRET);
}
