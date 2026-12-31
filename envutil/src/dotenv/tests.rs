use std::assert_matches;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rustix::fs::{CWD, FileType, Mode, mknodat};
use tempfile::TempDir;

use super::{DotenvOptions, apply};
use crate::{DotenvProblem, Env, Error};

const PATH_KEY: &str = "APP_DOTENV_PATH";
const ENABLE_KEY: &str = "APP_LOAD_DOTENV";

fn loaded(content: &[u8], vars: &[(&str, &str)], enable: bool) -> Result<Env, Error> {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("app.env");
    fs::write(&path, content).expect("write");
    let path_str = path.to_str().expect("path").to_owned();
    let mut pairs: Vec<(&str, &str)> = vec![(PATH_KEY, path_str.as_str())];
    pairs.extend_from_slice(vars);
    let mut env = Env::from_pairs(pairs);
    let options = DotenvOptions {
        enable_key: enable.then_some(ENABLE_KEY),
        path_key: Some(PATH_KEY),
    };
    apply(&mut env, None, options)?;
    Ok(env)
}

#[test]
fn lines_parse_export_tabs_quotes_and_preserve_process_vars() {
    let content = b"# comment\n\n  export  A = \"quoted value\"  \r\nB='single'\nC=\"\nD=x=y\nno equals\n=empty key\nA=second\nKEEP=dotenv\nexport\tE=tab\nexported=kept\n";
    let env = loaded(content, &[("KEEP", "process")], false).expect("load");
    let read = ["A", "B", "C", "D", "KEEP", "E", "exported"].map(|key| env.get(key));
    assert_eq!(
        read,
        [
            Some("quoted value"),
            Some("single"),
            Some("\""),
            Some("x=y"),
            Some("process"),
            Some("tab"),
            Some("kept"),
        ]
    );
}

#[test]
fn enable_key_and_explicit_path_control_loading() {
    let off = loaded(b"A=1\n", &[], true).expect("load");
    let on = loaded(b"A=1\n", &[(ENABLE_KEY, "true")], true).expect("load");
    let dir = TempDir::new().expect("dir");
    let explicit = dir.path().join("explicit.env");
    fs::write(&explicit, "A=from-explicit\n").expect("write");
    let mut env = Env::from_pairs([(PATH_KEY, "/nonexistent/ignored.env")]);
    apply(
        &mut env,
        Some(&explicit),
        DotenvOptions {
            enable_key: None,
            path_key: Some(PATH_KEY),
        },
    )
    .expect("explicit");
    assert_eq!(
        (off.get("A"), on.get("A"), env.get("A")),
        (None, Some("1"), Some("from-explicit"))
    );
}

#[test]
fn missing_file_is_skipped_and_directory_or_symlink_dir_is_refused() {
    let dir = TempDir::new().expect("dir");
    let missing = dir.path().join("missing.env");
    let linked = dir.path().join("linked.env");
    std::os::unix::fs::symlink(dir.path(), &linked).expect("symlink");
    let mut env_missing = Env::default();
    assert!(apply(&mut env_missing, Some(&missing), DotenvOptions::default()).is_ok());
    for target in [dir.path(), linked.as_path()] {
        let mut env = Env::default();
        let err = apply(&mut env, Some(target), DotenvOptions::default()).expect_err("refused");
        assert_matches!(
            err,
            Error::Dotenv {
                problem: DotenvProblem::Directory,
                ..
            },
        );
    }
}

#[test]
fn unreadable_directory_returns_io_error_with_source() {
    let dir = TempDir::new().expect("dir");
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).expect("mkdir");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod");
    let path = locked.join("app.env");
    let mut env = Env::default();
    let outcome = apply(&mut env, Some(&path), DotenvOptions::default());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("chmod");
    let err = outcome.expect_err("permission denied");
    let kind = std::error::Error::source(&err)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(kind, Some(std::io::ErrorKind::PermissionDenied));
}

#[test]
fn long_lines_above_64kib_work_while_files_stop_at_1_mib() {
    let long_value = "x".repeat(100 * 1024);
    let long_line = format!("LONG={long_value}\nB=1\n");
    let env = loaded(long_line.as_bytes(), &[], false).expect("long line");
    assert_eq!(
        (env.get("LONG").map(str::len), env.get("B")),
        (Some(100 * 1024), Some("1"))
    );
    let block = format!("A={}\n", "x".repeat(1021)).repeat(1024);
    assert_eq!(block.len(), 1 << 20);
    let fits = loaded(block.as_bytes(), &[], false).expect("1 MiB fits");
    let over = loaded(format!("{block}B=1\n").as_bytes(), &[], false).expect_err("over 1 MiB");
    assert_eq!(fits.get("A").map(str::len), Some(1021));
    assert_matches!(
        over,
        Error::Dotenv {
            problem: DotenvProblem::TooLarge { limit: 1_048_576 },
            ..
        },
    );
}

#[test]
fn nul_bytes_and_invalid_utf8_are_refused() {
    let nul = loaded(b"A=1\0\n", &[], false).expect_err("nul");
    let utf8 = loaded(&[b'A', b'=', 0xff, b'\n'], &[], false).expect_err("utf8");
    assert_matches!(
        nul,
        Error::Dotenv {
            problem: DotenvProblem::Nul { ref key },
            ..
        } if key == "A",
    );
    assert_matches!(
        utf8,
        Error::Dotenv {
            problem: DotenvProblem::NotUtf8,
            ..
        },
    );
}

#[test]
fn devices_and_fifos_are_refused_without_blocking() {
    let dir = TempDir::new().expect("dir");
    let fifo = dir.path().join("fifo.env");
    mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o600), 0).expect("mkfifo");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let outcomes = [Path::new("/dev/zero"), fifo.as_path()].map(|path| {
            let mut env = Env::default();
            apply(&mut env, Some(path), DotenvOptions::default())
        });
        sender.send(outcomes).expect("send");
    });
    let outcomes = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("dotenv loading returned");
    for outcome in outcomes {
        assert_matches!(
            outcome,
            Err(Error::Dotenv {
                problem: DotenvProblem::NotRegular,
                ..
            }),
        );
    }
}
