use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use tempfile::TempDir;

use crate::Env;

const SECRET: &str = "s3cret-value";

fn secret_file(dir: &TempDir, name: &str, content: &str, mode: u32) -> String {
    let path = dir.path().join(name);
    fs::write(&path, content).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod");
    path.to_str().expect("utf-8 path").to_owned()
}

fn read(path: &str) -> Result<String, String> {
    Env::from_vars([("TOKEN_FILE", path)])
        .string_or_secret_file("TOKEN")
        .map(|value| value.expect("TOKEN_FILE is set"))
        .map_err(|error| error.to_string())
}

fn problem(path: &str) -> String {
    let message = read(path).expect_err("refused");
    assert!(!message.contains(SECRET), "{message}");
    message
        .rsplit(&format!("{path:?} "))
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn private_files_are_read_and_trimmed() {
    let dir = TempDir::new().expect("dir");
    let owner_only = secret_file(&dir, "a", &format!("  {SECRET}\n"), 0o600);
    let group_read = secret_file(&dir, "b", SECRET, 0o440);
    let owner_write = secret_file(&dir, "c", SECRET, 0o640);
    assert_eq!(
        [read(&owner_only), read(&group_read), read(&owner_write)],
        [
            Ok(SECRET.to_owned()),
            Ok(SECRET.to_owned()),
            Ok(SECRET.to_owned())
        ]
    );
}

#[test]
fn unsafe_secret_files_are_refused_without_their_content() {
    let dir = TempDir::new().expect("dir");
    let target = secret_file(&dir, "target", SECRET, 0o600);
    let link = dir.path().join("link");
    symlink(&target, &link).expect("symlink");
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).expect("mkdir");
    let problems = [
        problem(link.to_str().expect("path")),
        problem(sub.to_str().expect("path")),
        problem(&secret_file(&dir, "world", SECRET, 0o644)),
        problem(&secret_file(&dir, "exec", SECRET, 0o700)),
        problem(&secret_file(&dir, "write-only", SECRET, 0o200)),
        problem(&secret_file(&dir, "group-write", SECRET, 0o660)),
        problem(&secret_file(&dir, "group-exec", SECRET, 0o610)),
        problem(&secret_file(&dir, "other-read", SECRET, 0o604)),
        problem(&secret_file(&dir, "other-write", SECRET, 0o602)),
        problem(&secret_file(&dir, "other-exec", SECRET, 0o601)),
        problem(&secret_file(&dir, "blank", " \n", 0o600)),
    ];
    assert_eq!(
        problems,
        [
            "must not be a symlink",
            "must be a regular file",
            "has insecure permissions -rw-r--r--",
            "has insecure permissions -rwx------",
            "has insecure permissions --w-------",
            "has insecure permissions -rw-rw----",
            "has insecure permissions -rw---x---",
            "has insecure permissions -rw----r--",
            "has insecure permissions -rw-----w-",
            "has insecure permissions -rw------x",
            "is empty",
        ]
    );
}

#[test]
fn a_missing_file_is_not_readable() {
    let missing = Path::new("/nonexistent/secret");
    assert_eq!(
        read(missing.to_str().expect("path")),
        Err(
            r#"envutil: secret file: TOKEN_FILE path "/nonexistent/secret" is not readable"#
                .to_owned()
        )
    );
    let error = Env::from_vars([("TOKEN_FILE", "/nonexistent/secret")])
        .string_or_secret_file("TOKEN")
        .expect_err("missing");
    let io = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(io, Some(std::io::ErrorKind::NotFound));
}

#[test]
fn read_failures_keep_the_io_error_as_their_source() {
    let error = Env::from_vars([("TOKEN_FILE", "/nonexistent/secret")])
        .string_or_secret_file("TOKEN")
        .expect_err("missing");
    let kind = std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(kind, Some(std::io::ErrorKind::NotFound));
}

#[test]
fn non_utf8_files_are_refused() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("binary");
    fs::write(&path, [0xff, 0xfe]).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod");
    assert_eq!(problem(path.to_str().expect("path")), "is not valid UTF-8");
}

#[test]
fn oversized_files_are_refused() {
    let dir = TempDir::new().expect("dir");
    let path = secret_file(&dir, "big", &"a".repeat(64 * 1024 + 1), 0o600);
    assert_eq!(problem(&path), "is larger than 65536 bytes");
}
