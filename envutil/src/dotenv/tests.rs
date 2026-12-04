use std::fs;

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
    apply(&mut env, options).map_err(|error| error.to_string())?;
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
    let outcomes = [missing, directory].map(|path| {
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
            ))
        ]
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
        |error: String| error.contains("envutil: dotenv line is longer than 65536 bytes path=");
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
fn unusable_content_is_refused() {
    let refused = [
        loaded(b"A=1\0\n", &[], false).err(),
        loaded(&[b'A', b'=', 0xff, b'\n'], &[], false).err(),
    ]
    .map(|error| error.map(|message| message.split(' ').take(3).collect::<Vec<_>>().join(" ")));
    assert_eq!(
        refused,
        [
            Some("envutil: set env".to_owned()),
            Some("envutil: dotenv file".to_owned()),
        ]
    );
}

#[test]
fn an_endless_file_stops_at_the_first_long_line() {
    let mut env = Env::from_vars(vec![(PATH_KEY, "/dev/zero")]);
    let options = DotenvOptions {
        enable_key: None,
        path_key: Some(PATH_KEY),
    };
    let error = apply(&mut env, options).map_err(|error| error.to_string());
    assert_eq!(
        error,
        Err("envutil: dotenv line is longer than 65536 bytes path=/dev/zero".to_owned())
    );
}
