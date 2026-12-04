use std::time::{Duration, Instant};

use super::*;

fn marshal(value: &Value) -> String {
    String::from_utf8(to_vec(value).expect("marshal")).expect("utf-8")
}

fn object(members: Vec<Member>) -> Object {
    Object::with(members)
}

#[test]
fn parse_preserves_lexemes_order_and_rejects_ambiguous_input() {
    let value =
        parse(r#"{"b":1,"2":true,"a":[9007199254740993,-0,1.50,1e2],"0":null}"#).expect("parse");
    assert_eq!(
        marshal(&value),
        r#"{"0":null,"2":true,"b":1,"a":[9007199254740993,-0,1.50,1e2]}"#
    );

    let deep_invalid = format!("{}{}", "[".repeat(129), "]".repeat(129));
    for input in [
        "",
        " ",
        r#"{"a":1,"a":2}"#,
        r#"{"a":1}{}"#,
        r#"{"a":1} 1"#,
        r#""\ud800""#,
        r#"{"\udc00":1}"#,
        "1e400",
        "-1e400",
        "[1,]",
        "{'a':1}",
        "NaN",
        deep_invalid.as_str(),
    ] {
        assert!(parse(input).is_err(), "accepted {input:?}");
    }

    let started = Instant::now();
    let unterminated = format!("\"{}", r#"\""#.repeat(32_768));
    assert!(parse(&unterminated).is_err());
    assert!(started.elapsed() < Duration::from_millis(500));

    let deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
    assert!(parse(&deep).is_ok());
    assert!(parse("123456789012345678901234567890").is_ok());
}

#[test]
fn parse_matches_go_jsontext_edges() {
    for (input, want) in [
        (r#""\ud83d\ude00""#, "\"😀\""),
        (r#""\u0000""#, "\"\\u0000\""),
        (r#""\/""#, "\"/\""),
        ("\"\u{7f}\u{2028}\"", "\"\u{7f}\u{2028}\""),
        (" \t\r\n[ ] ", "[]"),
        ("0e-999", "0e-999"),
        ("-0.0E+1", "-0.0E+1"),
    ] {
        assert_eq!(marshal(&parse(input).expect(input)), want, "{input:?}");
    }
    for input in [
        "01",
        "-",
        "1.",
        ".5",
        "+1",
        "1e",
        "1e+",
        "[01]",
        "\"\u{01}\"",
        r#""\x""#,
        r#""\ud800\u0041""#,
        r#""\ud800\ud800""#,
        r#""\u12""#,
        "\u{FEFF}{}",
        "\u{0B}1",
        "[1 2]",
        r#"{"a" 1}"#,
        r#"{"a":1,}"#,
        "tru",
        "nul",
    ] {
        assert!(parse(input).is_err(), "accepted {input:?}");
    }
}

#[test]
fn validate_agrees_with_the_value_parser() {
    let deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
    let too_deep = format!("{}{}", "[".repeat(129), "]".repeat(129));
    for input in [
        r#"{"a":1,"\u0061":2}"#,
        r#"{"a":{"b":1},"c":{"b":2}}"#,
        r#"[{"x":1},{"x":2,"x":3}]"#,
        r#"{"\ud83d\ude00":1,"😀":2}"#,
        r#"{"a\"b":1,"a\u0022b":2}"#,
        r#""\ud800""#,
        r#"{"a":"\u12"}"#,
        "\"\u{01}\"",
        "1e400",
        "-0.0E+1",
        "01",
        "[1,]",
        "{\"a\":1} x",
        "\u{FEFF}{}",
        deep.as_str(),
        too_deep.as_str(),
    ] {
        assert_eq!(
            validate(input).is_ok(),
            parse_numbers(input, |_| Ok(Value::Null)).is_ok(),
            "{input:?}"
        );
    }
    assert!(validate(r#"{"a":1,"\u0061":2}"#).is_err());
    assert!(validate(r#"{"\ud83d\ude00":1,"😀":2}"#).is_err());
    assert!(validate("1e400").is_ok());
}

#[test]
fn decode_text_matches_fatal_decoder() {
    assert_eq!(decode_text(b"\xEF\xBB\xBF{}"), Some("{}"));
    assert_eq!(decode_text(&[0xC3]), None);
}

#[test]
fn marshal_matches_json_stringify() {
    let value = object(vec![
        Member::new("s", "\"\\/\u{08}\u{0C}\n\r\t\u{01}\u{1f}한"),
        Member::new(
            "f",
            Value::Array(
                [
                    0.5,
                    1e21,
                    1e-7,
                    123_456_789.125,
                    -0.0,
                    5e-324,
                    1.797_693_134_862_315_7e308,
                    100.0,
                    0.000_001,
                ]
                .into_iter()
                .map(Value::Float)
                .collect(),
            ),
        ),
    ]);
    assert_eq!(
        marshal(&Value::Object(value)),
        "{\"s\":\"\\\"\\\\/\\b\\f\\n\\r\\t\\u0001\\u001f한\",\"f\":[0.5,1e+21,1e-7,123456789.125,0,5e-324,1.7976931348623157e+308,100,0.000001]}"
    );
}

#[test]
fn marshal_integer_boundaries() {
    let prefix = "x".repeat(63);
    let value = Value::Array(vec![
        Value::String(prefix.clone()),
        Value::Int(-123),
        Value::Int(i64::MIN),
        Value::Int(i64::MAX),
        Value::Uint(u64::MAX),
        Value::Int(0),
    ]);
    assert_eq!(
        marshal(&value),
        format!(
            "[\"{prefix}\",-123,-9223372036854775808,9223372036854775807,18446744073709551615,0]"
        )
    );
}

#[test]
fn object_set_keeps_javascript_property_order() {
    let mut value = object(vec![
        Member::new("x", 1),
        Member::new("10", 2),
        Member::new("1", 3),
        Member::new("01", 4),
    ]);
    value.set("x", 5);
    value.set("4294967295", 6);
    value.set("4294967294", 7);
    assert_eq!(value.names().join(","), "1,10,4294967294,x,01,4294967295");
}

fn many_keys(count: usize) -> String {
    let named = (0..count).map(|index| format!("\"k{index}\":{index}"));
    let numeric = (0..count).rev().map(|index| format!("\"{index}\":{index}"));
    format!("{{{}}}", named.chain(numeric).collect::<Vec<_>>().join(","))
}

#[test]
fn parse_many_keys_stays_near_linear() {
    const COUNT: usize = 60_000;
    let text = many_keys(COUNT);
    let started = Instant::now();
    let parsed = parse(&text).expect("parse");
    assert!(started.elapsed() < Duration::from_secs(2));
    let parsed = parsed.as_object().expect("object");
    let names = parsed.names();
    assert_eq!(parsed.len(), 2 * COUNT);
    assert_eq!(names[0], "0");
    assert_eq!(names[COUNT - 1], (COUNT - 1).to_string());
    assert_eq!(names[COUNT], "k0");
    let number = |text: &str| Some(Value::Number(Number::new(text)));
    assert_eq!(parsed.get("k54321").cloned(), number("54321"));
    assert_eq!(parsed.get("12345").cloned(), number("12345"));
}

fn numbered(count: i64) -> Object {
    let mut value = Object::new();
    for index in 0..count {
        value.set(format!("k{index}"), index);
    }
    value
}

#[test]
fn large_object_lookup_follows_changes() {
    let mut value = numbered(20);
    value.set("3", -3);
    value.delete("k5");
    value.set("1", -1);
    value.set("k7", 70);

    let mut want = vec!["1".to_owned(), "3".to_owned()];
    want.extend(
        (0..20)
            .filter(|index| *index != 5)
            .map(|index| format!("k{index}")),
    );
    assert_eq!(value.names(), want);
    let looked_up: Vec<_> = want.iter().map(|name| value.get(name)).collect();
    let stored: Vec<_> = value
        .members()
        .iter()
        .map(|member| Some(&member.value))
        .collect();
    assert_eq!(looked_up, stored);
    assert!(!value.has("k5"));
    assert_eq!(value.get("k7"), Some(&Value::Int(70)));
}

#[test]
fn object_clone_is_independent_of_later_changes() {
    let mut value = numbered(20);
    let clone = value.clone();
    value.delete("k5");
    value.set("1", -1);
    value.set("k7", 70);
    assert!(clone.has("k5"));
    assert!(!clone.has("1"));
    assert_eq!(clone.get("k7"), Some(&Value::Int(7)));
}

#[test]
fn object_delete_where_keeps_order_and_lookup() {
    for count in [0, 5, 20] {
        for mode in ["none", "some", "all"] {
            check_object_compaction(count, mode);
        }
    }
}

fn removed(mode: &str, item: &Value) -> bool {
    let Value::Int(number) = item else {
        panic!("non-integer fixture value")
    };
    mode == "all" || (mode == "some" && number % 2 == 0)
}

fn compaction_fixture(count: i64) -> Object {
    let mut value = numbered(count);
    value.set("10", 10);
    value.set("1", 1);
    value
}

type Lookup<'a> = (&'a str, Option<&'a Value>);

fn check_object_compaction(count: i64, mode: &str) {
    let mut value = compaction_fixture(count);
    let clone = value.clone();
    let kept: Vec<(&str, &Value)> = clone
        .iter()
        .filter(|(_, item)| !removed(mode, item))
        .collect();
    value.delete_where(|_, item| removed(mode, item));
    let names: Vec<&str> = kept.iter().map(|(name, _)| *name).collect();
    assert_eq!(value.names(), names, "{count}/{mode}");
    assert_eq!(value.len(), kept.len());
    let found: Vec<Lookup<'_>> = clone
        .iter()
        .map(|(name, _)| (name, value.get(name)))
        .collect();
    let want: Vec<Lookup<'_>> = clone
        .iter()
        .map(|(name, item)| (name, Some(item).filter(|item| !removed(mode, item))))
        .collect();
    assert_eq!(found, want, "{count}/{mode}");
    check_compacted_updates(value, &clone);
}

fn check_compacted_updates(mut value: Object, clone: &Object) {
    value.set("1", -1);
    value.set("new", 99);
    value.delete("10");
    assert_eq!(value.get("1"), Some(&Value::Int(-1)));
    assert_eq!(value.get("new"), Some(&Value::Int(99)));
    assert!(!value.has("10"));
    assert_eq!(clone.get("1"), Some(&Value::Int(1)));
    assert!(!clone.has("new"));
    assert!(clone.has("10"));
}

#[test]
fn text_helpers_follow_javascript_semantics() {
    assert_eq!(code_points("a😀"), 2);
    assert_eq!(utf16_length("a😀"), 3);
    assert!(has_control("a\u{85}"));
    assert!(!has_control("a\u{a0}"));
    assert_eq!(trim("\u{feff} a \u{85}"), "a \u{85}");
}

#[test]
fn marshal_rejects_unsupported_values() {
    let value = object(vec![
        Member::new("text", "한😀\u{0}\n\"\\"),
        Member::new("number", Number::new("1.50")),
    ]);
    assert_eq!(
        marshal(&Value::Object(value)),
        r#"{"text":"한😀\u0000\n\"\\","number":1.50}"#
    );
    for invalid in [
        Value::Float(f64::INFINITY),
        Value::Float(f64::NAN),
        Value::Number(Number::new("")),
        Value::Array(vec![Value::from("prefix"), Value::Float(f64::NEG_INFINITY)]),
    ] {
        assert_eq!(to_vec(&invalid), Err(Unsupported));
    }
}

#[test]
fn float_ties_between_shortest_digits_pick_the_even_one() {
    for (exact, want) in [
        ("82080058698655.625", "82080058698655.62"),
        ("-85211181640625.125", "-85211181640625.12"),
        ("4199829101562.03125", "4199829101562.0312"),
        ("986267089843750.75", "986267089843750.8"),
        ("191284179687.109375", "191284179687.10938"),
        ("5.9604644775390625e-8", "5.960464477539063e-8"),
        ("0.1", "0.1"),
        ("1e21", "1e+21"),
        ("-0", "0"),
    ] {
        let value: f64 = exact.parse().expect("float");
        assert_eq!(format_float(value).as_deref(), Some(want), "{exact}");
    }
}

#[test]
fn parsed_objects_keep_order_and_independent_clones() {
    for (raw, want) in [
        ("{}", "{}"),
        (
            r#"{"b":1,"a":2,"01":3,"4294967295":4}"#,
            r#"{"b":1,"a":2,"01":3,"4294967295":4}"#,
        ),
        (
            r#"{"10":1,"2":2,"0":3,"4294967294":4}"#,
            r#"{"0":3,"2":2,"10":1,"4294967294":4}"#,
        ),
        (
            r#"{"b":1,"10":2,"a":3,"2":4}"#,
            r#"{"2":4,"10":2,"b":1,"a":3}"#,
        ),
        (
            r#"{"k0":0,"k1":1,"k2":2,"k3":3,"k4":4,"k5":5,"k6":6,"k7":7,"k8":8,"nested":{"x":1}}"#,
            r#"{"k0":0,"k1":1,"k2":2,"k3":3,"k4":4,"k5":5,"k6":6,"k7":7,"k8":8,"nested":{"x":1}}"#,
        ),
    ] {
        check_parsed_clone(raw, want);
    }
}

fn check_parsed_clone(raw: &str, want: &str) {
    let Value::Object(mut parsed) = parse(raw).expect(raw) else {
        panic!("object")
    };
    let clone = parsed.clone();
    parsed.delete("k3");
    parsed.set("1", Number::new("42"));
    parsed.set("new", true);
    if let Some(nested) = parsed.get_mut("nested").and_then(Value::as_object_mut) {
        nested.set("x", false);
    }
    assert_eq!(marshal(&Value::Object(clone)), want);
    assert!(!parsed.has("k3"));
    assert_eq!(parsed.get("1"), Some(&Value::Number(Number::new("42"))));
    assert_eq!(parsed.get("new"), Some(&Value::Bool(true)));
    let missing: Vec<&str> = parsed
        .names()
        .into_iter()
        .filter(|name| !parsed.has(name))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn number_lexemes_round_trip_like_the_go_fuzz_property() {
    let mut seeds = vec![
        "-0".to_owned(),
        "\t9007199254740993\r".to_owned(),
        "1.500e+02".to_owned(),
        "1e400".to_owned(),
        "9".repeat(320),
        "1 2".to_owned(),
        "01".to_owned(),
        "0\u{0}".to_owned(),
        "[]".to_owned(),
        "0e-999".to_owned(),
    ];
    seeds.extend(
        [
            "-1.5e-3",
            "2E+308",
            "1.7976931348623157e308",
            "-12",
            "1.",
            "-01",
        ]
        .map(str::to_owned),
    );
    for raw in seeds {
        let lexeme = raw.trim_matches([' ', '\t', '\r', '\n']);
        let mut want = grammar(lexeme);
        if want && lexeme.contains(['.', 'e', 'E']) {
            want = lexeme.parse::<f64>().is_ok_and(f64::is_finite);
        }
        let parsed = parse(&raw);
        let number = parsed.as_ref().ok().and_then(Value::as_number);
        assert_eq!(number.is_some(), want, "{raw:?}");
        if let Some(number) = number {
            assert_eq!(number.as_str(), lexeme);
        }
    }
}

fn grammar(lexeme: &str) -> bool {
    let body = lexeme.trim_prefix('-');
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (integer, fraction) = match mantissa.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (mantissa, None),
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let integer_ok = digits(integer) && (integer == "0" || !integer.starts_with('0'));
    let fraction_ok = fraction.is_none_or(digits);
    let exponent_ok = exponent.is_none_or(|exponent| digits(exponent.trim_prefix(['+', '-'])));
    integer_ok && fraction_ok && exponent_ok
}
