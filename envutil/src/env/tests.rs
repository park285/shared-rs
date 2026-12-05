use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

use super::Env;

fn env(pairs: &[(&str, &str)]) -> Env {
    Env::from_vars(pairs.iter().copied())
}

fn shown<T>(result: Result<T, crate::Error>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

#[test]
fn integers_follow_go_atoi_and_hide_the_value() {
    let env = env(&[
        ("A", "42"),
        ("B", " -7 "),
        ("C", "+5"),
        ("D", "4x2"),
        ("E", "99999999999999999999"),
        ("F", "-"),
    ]);
    let read = ["A", "B", "C", "D", "E", "F", "UNSET"].map(|key| shown(env.int(key)));
    assert_eq!(
        read,
        [
            Ok(Some(42)),
            Ok(Some(-7)),
            Ok(Some(5)),
            Err("envutil: invalid int env D (invalid syntax)".to_owned()),
            Err("envutil: invalid int env E (value out of range)".to_owned()),
            Err("envutil: invalid int env F (invalid syntax)".to_owned()),
            Ok(None),
        ]
    );
    let wide = ["A", "D", "E"].map(|key| shown(env.int64(key)));
    assert_eq!(
        wide,
        [
            Ok(Some(42)),
            Err("envutil: invalid int64 env D (invalid syntax)".to_owned()),
            Err("envutil: invalid int64 env E (value out of range)".to_owned()),
        ]
    );
}

#[test]
fn booleans_accept_go_spellings() {
    let env = env(&[
        ("T1", "YES"),
        ("T2", " on "),
        ("T3", "y"),
        ("F1", "Off"),
        ("F2", "0"),
        ("BAD", "enabled"),
    ]);
    let read = ["T1", "T2", "T3", "F1", "F2", "BAD", "UNSET"].map(|key| shown(env.bool(key)));
    assert_eq!(
        read,
        [
            Ok(Some(true)),
            Ok(Some(true)),
            Ok(Some(true)),
            Ok(Some(false)),
            Ok(Some(false)),
            Err("envutil: invalid bool env BAD (invalid syntax)".to_owned()),
            Ok(None),
        ]
    );
}

#[test]
fn values_that_are_not_unicode_are_refused_by_key() {
    let env = Env::from_vars([(OsString::from("RAW"), OsString::from_vec(vec![b'a', 0xff]))]);
    let read = (
        shown(env.get("RAW")),
        env.var_os("RAW").map(OsStringExt::into_vec),
    );
    assert_eq!(
        read,
        (
            Err("envutil: env RAW is not valid UTF-8".to_owned()),
            Some(vec![b'a', 0xff])
        )
    );
}

#[test]
fn a_value_and_its_file_cannot_both_be_set() {
    let env = env(&[("TOKEN", "inline-secret"), ("TOKEN_FILE", "/nowhere")]);
    let read = [
        shown(env.string_or_secret_file("TOKEN")),
        shown(Env::default().string_or_secret_file("TOKEN")),
        shown(self::env(&[("TOKEN", " inline-secret ")]).string_or_secret_file("TOKEN")),
    ];
    assert_eq!(
        read,
        [
            Err("envutil: TOKEN and TOKEN_FILE are both set".to_owned()),
            Ok(None),
            Ok(Some("inline-secret".to_owned())),
        ]
    );
}

#[test]
fn get_trims_and_reports_blank_as_unset() {
    let env = env(&[("SET", "  value \t"), ("BLANK", " \n ")]);
    let read = [
        shown(env.get("SET")),
        shown(env.get("BLANK")),
        shown(env.get("UNSET")),
    ];
    assert_eq!(read, [Ok(Some("value".to_owned())), Ok(None), Ok(None)]);
}
