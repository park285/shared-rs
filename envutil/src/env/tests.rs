use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use tempfile::TempDir;

use super::Env;
use crate::{DotenvOptions, Error};

fn env(pairs: &[(&str, &str)]) -> Env {
    Env::from_pairs(pairs.iter().copied())
}

#[test]
fn debug_hides_values() {
    let env = env(&[("API_KEY", "super-secret-123"), ("PORT", "8080")]);
    let formatted = format!("{env:?}");
    assert!(formatted.contains("API_KEY"));
    assert!(formatted.contains("PORT"));
    assert!(!formatted.contains("super-secret-123"));
    assert!(!formatted.contains("8080"));
}

#[test]
fn parse_and_parse_or_handle_typed_values() {
    let env = env(&[
        ("PORT", " 8080 "),
        ("SIGNED", "-7"),
        ("BAD", "4x2"),
        ("OVERFLOW", "99999999999999999999999"),
    ]);
    assert_eq!(
        [
            env.parse::<u16>("PORT").expect("port"),
            Some(env.parse_or::<u16>("UNSET", 3000).expect("default")),
            Some(env.parse_or::<u16>("PORT", 3000).expect("override")),
        ],
        [Some(8080), Some(3000), Some(8080)]
    );
    assert_eq!(
        [
            env.parse::<i64>("SIGNED").expect("signed"),
            env.parse::<i64>("UNSET").expect("unset"),
        ],
        [Some(-7), None]
    );
    assert!(matches!(env.parse::<i64>("BAD"), Err(Error::Parse { .. })));
    assert!(matches!(
        env.parse::<i64>("OVERFLOW"),
        Err(Error::Parse { .. })
    ));
}

#[test]
fn booleans_accept_standard_spellings() {
    let env = env(&[
        ("T1", "YES"),
        ("T2", " on "),
        ("T3", "y"),
        ("T4", "1"),
        ("T5", "True"),
        ("F1", "Off"),
        ("F2", "0"),
        ("F3", "No"),
        ("F4", "n"),
        ("F5", "FALSE"),
        ("BAD", "enabled"),
    ]);
    let trues = ["T1", "T2", "T3", "T4", "T5"].map(|k| env.bool(k).expect("bool"));
    let falses = ["F1", "F2", "F3", "F4", "F5"].map(|k| env.bool(k).expect("bool"));
    assert_eq!(trues, [Some(true); 5]);
    assert_eq!(falses, [Some(false); 5]);
    assert_eq!(env.bool("UNSET").expect("unset"), None);
    assert!(matches!(env.bool("BAD"), Err(Error::Parse { .. })));
}

#[test]
fn non_utf8_values_and_paths_behave_consistently() {
    let raw_bytes = vec![b'a', 0xff];
    let env = Env::from_pairs([
        (OsString::from("RAW"), OsString::from_vec(raw_bytes.clone())),
        (
            OsString::from("UTF8_PATH"),
            OsString::from("  /var/lib/iris \n"),
        ),
        (OsString::from("BLANK_PATH"), OsString::from("  \t ")),
    ]);
    assert_eq!(
        (
            env.get("RAW"),
            env.var_os("RAW").map(OsStr::as_encoded_bytes),
            env.path("RAW"),
            env.path("UTF8_PATH"),
            env.path("BLANK_PATH"),
            env.path("MISSING"),
        ),
        (
            None,
            Some([b'a', 0xff].as_slice()),
            Some(PathBuf::from(OsString::from_vec(raw_bytes))),
            Some(PathBuf::from("/var/lib/iris")),
            None,
            None,
        )
    );
    assert!(matches!(
        env.parse::<i64>("RAW"),
        Err(Error::NotUtf8 { .. })
    ));
    assert!(matches!(env.bool("RAW"), Err(Error::NotUtf8 { .. })));
    assert!(matches!(env.require("RAW"), Err(Error::NotUtf8 { .. })));
}

#[test]
fn secret_rejects_conflict_and_reads_inline_or_unset() {
    let conflict = env(&[("TOKEN", "inline-secret"), ("TOKEN_FILE", "/nowhere")]);
    let inline = env(&[("TOKEN", " inline-secret ")]);
    assert!(matches!(
        conflict.secret("TOKEN"),
        Err(Error::Conflict { ref key }) if key == "TOKEN"
    ));
    assert!(Env::default().secret("TOKEN").expect("unset").is_none());
    let read = inline.secret("TOKEN").expect("inline").expect("some");
    assert_eq!(read.expose(), "inline-secret");
}

#[test]
fn get_and_require_handle_blank_and_missing() {
    let env = env(&[("SET", "  value \t"), ("BLANK", " \n ")]);
    assert_eq!(
        [env.get("SET"), env.get("BLANK"), env.get("UNSET")],
        [Some("value"), None, None]
    );
    assert_eq!(env.require("SET").expect("present"), "value");
    assert!(matches!(env.require("BLANK"), Err(Error::Missing { .. })));
    assert!(matches!(env.require("UNSET"), Err(Error::Missing { .. })));
}

#[test]
fn load_reads_explicit_dotenv_path() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("custom.env");
    fs::write(&path, "ENVUTIL_TEST_EXPLICIT_ONLY=loaded-ok\n").expect("write");
    let loaded = Env::load(Some(&path), DotenvOptions::default()).expect("load");
    assert_eq!(loaded.get("ENVUTIL_TEST_EXPLICIT_ONLY"), Some("loaded-ok"));
}
