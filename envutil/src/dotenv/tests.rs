use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rustix::fs::{CWD, FileType, Mode, mknodat};

use tempfile::TempDir;

use super::{DotenvOptions, apply};
use crate::Env;

const PATH_KEY: &str = "APP_DOTENV_PATH";
const ENABLE_KEY: &str = "APP_LOAD_DOTENV";

fn loaded(content: &[u8], vars: &[(&str, &str)], enable: bool) -> Result<Env, String> {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("app.env");
    fs::write(&path, content).expect("write");
    let path = path.to_str().expect("path").to_owned();
    let mut pairs: Vec<(&str, &str)> = vec![(PATH_KEY, path.as_str())];
    pairs.extend_from_slice(vars);
    let mut env = Env::from_vars(pairs);
    let options = DotenvOptions {
        enable_key: enable.then_some(ENABLE_KEY),
        path_key: Some(PATH_KEY),
    };
    apply(&mut env, options).map_err(|error| error.to_string().replace(&path, "PATH"))?;
    Ok(env)
}

fn value(env: &Env, key: &str) -> Option<String> {
    env.var_os(key)
        .map(|value| value.to_string_lossy().into_owned())
}

#[test]
fn lines_follow_the_go_loader() {
    let content = b"# comment\n\n  export  A = \"quoted value\"  \r\nB='single'\nC=\"\nD=x=y\nno equals\n=empty key\nA=second\nKEEP=dotenv\nexport\tE=tab\n";
    let env = loaded(content, &[("KEEP", "process")], false).expect("load");
    let read = ["A", "B", "C", "D", "KEEP", "export\tE"].map(|key| value(&env, key));
    assert_eq!(
        read,
        [
            Some("quoted value".to_owned()),
            Some("single".to_owned()),
            Some("\"".to_owned()),
            Some("x=y".to_owned()),
            Some("process".to_owned()),
            Some("tab".to_owned()),
        ]
    );
}

#[test]
fn the_enable_key_defaults_to_off() {
    let off = loaded(b"A=1\n", &[], true).expect("load");
    let on = loaded(b"A=1\n", &[(ENABLE_KEY, "true")], true).expect("load");
    assert_eq!(
        (value(&off, "A"), value(&on, "A")),
        (None, Some("1".to_owned()))
    );
}

#[test]
fn a_missing_file_is_skipped_and_a_directory_is_refused() {
    let dir = TempDir::new().expect("dir");
    let missing = dir.path().join("missing.env");
    let missing = missing.to_str().expect("path");
    let directory = dir.path().to_str().expect("path");
    let linked = dir.path().join("linked.env");
    std::os::unix::fs::symlink(dir.path(), &linked).expect("symlink");
    let linked = linked.to_str().expect("path");
    let outcomes = [missing, directory, linked].map(|path| {
        let mut env = Env::from_vars([(PATH_KEY, path)]);
        let options = DotenvOptions {
            enable_key: None,
            path_key: Some(PATH_KEY),
        };
        apply(&mut env, options).map_err(|error| error.to_string())
    });
    assert_eq!(
        outcomes,
        [
            Ok(()),
            Err(format!(
                "envutil: dotenv path is directory path={directory}"
            )),
            Err(format!("envutil: dotenv path is directory path={linked}")),
        ]
    );
}

#[test]
fn an_unreadable_directory_fails_the_stat() {
    let dir = TempDir::new().expect("dir");
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).expect("mkdir");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod");
    let path = locked.join("app.env");
    let path = path.to_str().expect("path");
    let mut env = Env::from_vars([(PATH_KEY, path)]);
    let options = DotenvOptions {
        enable_key: None,
        path_key: Some(PATH_KEY),
    };
    let outcome = apply(&mut env, options).map_err(|error| {
        let io = std::error::Error::source(&error)
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        (error.to_string(), io)
    });
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("chmod");
    assert_eq!(
        outcome,
        Err((
            format!("envutil: stat dotenv file failed path={path}"),
            Some(std::io::ErrorKind::PermissionDenied)
        ))
    );
}

fn line(bytes: usize, ending: &str) -> String {
    format!("A={}{ending}B=1\n", "x".repeat(bytes - 2))
}

type Loaded = (usize, Option<String>);

fn outcome(content: &str) -> Result<Loaded, String> {
    let env = loaded(content.as_bytes(), &[], false)?;
    let length = env.var_os("A").map_or(0, |value| value.len());
    Ok((length, value(&env, "B")))
}

#[test]
fn lines_stop_one_byte_short_of_64_kib() {
    let too_long =
        |error: String| error.contains("envutil: dotenv line is longer than 65535 bytes path=");
    let read = [
        outcome(&line(65_535, "\n")).map_err(too_long),
        outcome(&line(65_534, "\r\n")).map_err(too_long),
        outcome(&line(65_536, "\n")).map_err(too_long),
        outcome(&line(65_535, "\r\n")).map_err(too_long),
    ];
    assert_eq!(
        read,
        [
            Ok((65_533, Some("1".to_owned()))),
            Ok((65_532, Some("1".to_owned()))),
            Err(true),
            Err(true),
        ]
    );
}

#[test]
fn files_stop_at_1_mib() {
    let block = format!("A={}\n", "x".repeat(1021)).repeat(1024);
    assert_eq!(block.len(), 1 << 20);
    let fits = outcome(&block).map(|(length, _)| length);
    let over = loaded(format!("{block}B=1\n").as_bytes(), &[], false).err();
    assert_eq!(
        (fits, over),
        (
            Ok(1021),
            Some("envutil: dotenv file is larger than 1048576 bytes path=PATH".to_owned())
        )
    );
}

#[test]
fn unusable_content_is_refused() {
    let refused = [
        loaded(b"A=1\0\n", &[], false).err(),
        loaded(&[b'A', b'=', 0xff, b'\n'], &[], false).err(),
    ];
    assert_eq!(
        refused,
        [
            Some("envutil: dotenv entry A contains a NUL byte path=PATH".to_owned()),
            Some("envutil: dotenv file is not valid UTF-8 path=PATH".to_owned()),
        ]
    );
}

#[test]
fn devices_and_fifos_are_refused_without_blocking() {
    let dir = TempDir::new().expect("dir");
    let fifo = dir.path().join("fifo.env");
    mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o600), 0).expect("mkfifo");
    let fifo = fifo.to_str().expect("path").to_owned();
    let (sender, receiver) = mpsc::channel();
    let paths = ["/dev/zero".to_owned(), fifo.clone()];
    thread::spawn(move || {
        let outcomes = paths.map(|path| {
            let mut env = Env::from_vars([(PATH_KEY, path)]);
            let options = DotenvOptions {
                enable_key: None,
                path_key: Some(PATH_KEY),
            };
            apply(&mut env, options).map_err(|error| error.to_string())
        });
        sender.send(outcomes).expect("send");
    });
    let outcomes = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("dotenv loading returned");
    assert_eq!(
        outcomes,
        [
            Err("envutil: dotenv file must be regular file path=/dev/zero".to_owned()),
            Err(format!(
                "envutil: dotenv file must be regular file path={fifo}"
            )),
        ]
    );
}
