use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::IntoDeserializer;

use super::{Invalid, RawJson, Reason, Syntax, from_bytes, from_str, validate, validate_bytes};

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Record {
    name: String,
    #[serde(default)]
    count: u32,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
enum Action {
    Ping,
    Count(u64),
    Pair(i32, i32),
    Move { x: i32, y: i32 },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum Dynamic {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
    Text(String),
    Flag(bool),
    List(Vec<Self>),
}

#[test]
fn accepts_strict_json() {
    let deep = format!("{}{}", "[".repeat(127), "]".repeat(127));
    for input in [
        r#"{"b":1,"2":true,"a":[9007199254740993,-0,1.50,1e2],"0":null}"#,
        r#"{"a":{"b":1},"c":{"b":2}}"#,
        r#""\ud83d\ude00""#,
        r#""\u0000""#,
        r#""\/""#,
        "\"\u{7f}\u{2028}\"",
        " \t\r\n[ ] ",
        "0e-999",
        "-0.0E+1",
        "123456789012345678901234567890",
        deep.as_str(),
    ] {
        assert!(validate(input).is_ok(), "refused {input:?}");
    }
}

#[test]
fn refuses_malformed_and_ambiguous_json() {
    let too_deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
    let huge = "1".repeat(400);
    let huge_negative = format!("-{}", "9".repeat(310));
    for input in [
        "",
        " ",
        r#"{"a":1,"a":2}"#,
        r#"{"a":1,"\u0061":2}"#,
        r#"{"\ud83d\ude00":1,"😀":2}"#,
        r#"{"a\"b":1,"a\u0022b":2}"#,
        r#"{"a":1}{}"#,
        r#"{"a":1} 1"#,
        r#""\ud800""#,
        r#"{"\udc00":1}"#,
        r#""\ud800\u0041""#,
        r#""\ud800\ud800""#,
        r#""\u12""#,
        r#""\x""#,
        "\"\u{01}\"",
        "1e400",
        "-1e400",
        "[1,]",
        "{'a':1}",
        "NaN",
        "01",
        "-",
        "1.",
        ".5",
        "+1",
        "1e",
        "1e+",
        "[01]",
        "\u{FEFF}{}",
        "\u{0B}1",
        "[1 2]",
        r#"{"a" 1}"#,
        r#"{"a":1,}"#,
        "tru",
        "nul",
        "nullx",
        "123abc",
        too_deep.as_str(),
        huge.as_str(),
        huge_negative.as_str(),
    ] {
        assert!(validate(input).is_err(), "accepted {input:?}");
    }
}

#[test]
fn validate_and_from_bytes_report_utf8_offset() {
    assert_eq!(validate_bytes(br#" {"a":1} "#), Ok(()));
    let invalid = validate_bytes(b"\"\xff\"").unwrap_err();
    assert_eq!(invalid, Invalid::at(1, Reason::Utf8));
    let decoded = from_bytes::<String>(b"\"\xff\"").unwrap_err();
    assert_eq!(decoded, Invalid::at(1, Reason::Utf8));
    assert_eq!(
        from_bytes::<Record>(br#"{"name":"ok"}"#),
        Ok(Record {
            name: "ok".to_owned(),
            count: 0,
        })
    );
}

#[test]
fn errors_report_exact_offset_and_reason() {
    let shallow = Syntax {
        max_depth: 1,
        ..Syntax::STRICT
    };
    let found = [
        validate("[1,]"),
        validate(r#"{"a":1,"a":2}"#),
        validate("[1] x"),
        validate(r#"["a\x"]"#),
        validate("[\"\u{1}\"]"),
        validate("[1e400]"),
        shallow.validate("[[1]]"),
        validate(r#"["\udc00"]"#),
        validate("[tru]"),
        validate(""),
    ]
    .map(|outcome| outcome.err().map(|error| (error.offset, error.reason)));
    assert_eq!(
        found,
        [
            Some((3, Reason::Syntax)),
            Some((7, Reason::DuplicateKey("a".to_owned()))),
            Some((4, Reason::Trailing)),
            Some((3, Reason::Escape)),
            Some((2, Reason::Control)),
            Some((1, Reason::NonFiniteNumber)),
            Some((1, Reason::Depth)),
            Some((2, Reason::Escape)),
            Some((1, Reason::Syntax)),
            Some((0, Reason::Syntax)),
        ]
    );
}

#[test]
fn strict_vs_strict_exact_struct_fields() {
    let input_default = r#"{"name":"alice"}"#;
    assert_eq!(
        from_str::<Record>(input_default),
        Ok(Record {
            name: "alice".to_owned(),
            count: 0,
        })
    );
    assert_eq!(
        Syntax::STRICT_EXACT.from_str::<Record>(input_default),
        Err(Invalid::at(15, Reason::MissingField("count")))
    );

    let input_extra = r#"{"name":"alice","count":3,"extra":{"dup":1}}"#;
    assert_eq!(
        from_str::<Record>(input_extra),
        Ok(Record {
            name: "alice".to_owned(),
            count: 3,
        })
    );
    assert_eq!(
        Syntax::STRICT_EXACT.from_str::<Record>(input_extra),
        Err(Invalid::at(26, Reason::UnknownField("extra".to_owned())))
    );
}

#[test]
fn struct_rejects_non_object_duplicate_keys_and_bad_ignored_fields() {
    assert_eq!(
        from_str::<Record>("[1, 2]").unwrap_err().reason,
        Reason::ExpectedObjectForStruct
    );
    assert_eq!(
        from_str::<Record>(r#"{"name":"a","name":"b"}"#),
        Err(Invalid::at(12, Reason::DuplicateKey("name".to_owned())))
    );
    assert_eq!(
        from_str::<Record>(r#"{"name":"a","extra":{"x":1,"x":2}}"#),
        Err(Invalid::at(27, Reason::DuplicateKey("x".to_owned())))
    );
    assert_eq!(
        from_str::<Record>(r#"{"count":1}"#).unwrap_err().reason,
        Reason::MissingField("name")
    );
}

#[test]
fn enum_variants_round_trip() {
    assert_eq!(from_str::<Action>(r#""Ping""#), Ok(Action::Ping));
    assert_eq!(from_str::<Action>(r#"{"Count":7}"#), Ok(Action::Count(7)));
    assert_eq!(
        from_str::<Action>(r#"{"Pair":[1,-2]}"#),
        Ok(Action::Pair(1, -2))
    );
    assert_eq!(
        from_str::<Action>(r#"{"Move":{"x":3,"y":4}}"#),
        Ok(Action::Move { x: 3, y: 4 })
    );
}

#[test]
fn enum_enforces_depth_and_single_member() {
    let depth1 = Syntax {
        max_depth: 1,
        ..Syntax::STRICT
    };
    assert_eq!(
        depth1.from_str::<Action>(r#"{"Count":7}"#),
        Ok(Action::Count(7))
    );
    let err = depth1
        .from_str::<Action>(r#"{"Move":{"x":3,"y":4}}"#)
        .unwrap_err();
    assert_eq!(err.reason, Reason::Depth);
    assert!(from_str::<Action>(r#"{"Count":1,"Ping":2}"#).is_err());
    assert!(from_str::<Action>("{}").is_err());

    let depth0 = Syntax {
        max_depth: 0,
        ..Syntax::STRICT
    };
    assert_eq!(depth0.from_str::<Action>(r#""Ping""#), Ok(Action::Ping));
    assert_eq!(
        depth0
            .from_str::<Action>(r#"{"Count":7}"#)
            .unwrap_err()
            .reason,
        Reason::Depth
    );
}

#[test]
fn option_checks_null_token_boundary() {
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    struct Holder {
        v: Option<i32>,
    }
    assert_eq!(from_str::<Option<i32>>("null"), Ok(None));
    assert_eq!(from_str::<Option<i32>>("42"), Ok(Some(42)));
    assert_eq!(from_str::<Holder>(r#"{"v":null}"#), Ok(Holder { v: None }));
    assert!(from_str::<Option<i32>>("nullx").is_err());
    assert!(from_str::<Vec<Option<i32>>>("[nullx]").is_err());
    assert!(from_str::<Holder>(r#"{"v":nullx}"#).is_err());
    assert!(from_str::<Option<i32>>("nul").is_err());
}

#[test]
fn i128_u128_integers_and_untagged_any() {
    let max_u = u128::MAX.to_string();
    let min_i = i128::MIN.to_string();
    assert_eq!(from_str::<u128>(&max_u), Ok(u128::MAX));
    assert_eq!(from_str::<i128>(&min_i), Ok(i128::MIN));
    assert_eq!(
        from_str::<u128>("-1").unwrap_err().reason,
        Reason::ExpectedInteger
    );
    assert_eq!(
        from_str::<i64>("1.0").unwrap_err().reason,
        Reason::ExpectedInteger
    );
    assert_eq!(
        from_str::<i64>(r#""1""#).unwrap_err().reason,
        Reason::ExpectedInteger
    );

    let list_json = r#"[42,-7,1.5,"hi",true]"#;
    assert_eq!(
        from_str::<Dynamic>(list_json),
        Ok(Dynamic::List(vec![
            Dynamic::Unsigned(42),
            Dynamic::Signed(-7),
            Dynamic::Float(1.5),
            Dynamic::Text("hi".to_owned()),
            Dynamic::Flag(true),
        ]))
    );
}

#[test]
fn zero_copy_borrowed_strings_and_maps() {
    #[derive(Debug, Deserialize)]
    struct Borrowed<'a> {
        plain: &'a str,
        escaped: Cow<'a, str>,
    }
    let input = r#"{"plain":"hello","escaped":"a\nb"}"#;
    let parsed: Borrowed<'_> = from_str(input).expect("borrow");
    assert_eq!(parsed.plain, "hello");
    assert_eq!(parsed.escaped, "a\nb");
    assert!(
        input
            .as_bytes()
            .as_ptr_range()
            .contains(&parsed.plain.as_ptr())
    );

    let map: BTreeMap<&str, i32> = from_str(r#"{"k1":1,"k2":2}"#).expect("map");
    assert_eq!(map.get("k1"), Some(&1));
    assert_eq!(map.get("k2"), Some(&2));
}

#[test]
fn string_boundaries_preserve_borrowed_text_and_decoded_escapes() {
    for len in 0..=64 {
        let text = format!("{}한😃", "x".repeat(len));
        let plain = format!(r#""{text}""#);
        let parsed = from_str::<&str>(&plain).unwrap();
        assert_eq!(parsed, text);
        assert_eq!(parsed.as_ptr(), plain[1..].as_ptr());

        let input = format!(r#""{text}\n{text}\\\"\u0000\ud834\udd1e{text}""#);
        let expected = format!("{text}\n{text}\\\"\0𝄞{text}");
        assert_eq!(from_str::<String>(&input), Ok(expected));
        assert_eq!(from_str::<RawJson>(&input).unwrap().as_str(), input);
        assert_eq!(validate(&input), Ok(()));
    }
}

fn assert_string_error(input: &str, offset: usize, reason: Reason) {
    let expected = Invalid::at(offset, reason);
    assert_eq!(validate(input).unwrap_err(), expected, "{input:?}");
    assert_eq!(
        from_str::<String>(input).unwrap_err(),
        expected,
        "{input:?}"
    );
    assert_eq!(
        from_str::<RawJson>(input).unwrap_err(),
        expected,
        "{input:?}"
    );
}

#[test]
fn string_controls_report_the_first_offending_byte() {
    for len in 0..=48 {
        let text = "a".repeat(len);
        for prefix in [format!("\"{text}"), format!(r#""한\n{text}"#)] {
            for control in '\0'..='\u{1f}' {
                let input = format!("{prefix}{control}한글😃{text}\"");
                assert_string_error(&input, prefix.len(), Reason::Control);
            }
        }
    }
}

#[test]
fn incomplete_strings_keep_escape_and_eof_offsets() {
    for len in 0..=48 {
        let prefix = format!(r#""\t😃{}"#, "x".repeat(len));
        for suffix in [r"\q", r"\u12", r"\ud800", r"\udc00"] {
            assert_string_error(&format!("{prefix}{suffix}"), prefix.len(), Reason::Escape);
        }
        for input in [format!("{prefix}\\"), prefix] {
            assert_string_error(&input, input.len(), Reason::Syntax);
        }
    }
}

#[test]
fn raw_json_captures_and_decodes_safely() {
    #[derive(Debug, Deserialize)]
    struct Envelope {
        id: u64,
        payload: RawJson,
    }
    let input = r#"{"id":9,"payload":{"name":"bob","count":2}}"#;
    let env: Envelope = from_str(input).expect("envelope");
    assert_eq!(env.id, 9);
    assert_eq!(env.payload.as_str(), r#"{"name":"bob","count":2}"#);
    assert_eq!(
        env.payload.decode::<Record>(Syntax::STRICT_EXACT),
        Ok(Record {
            name: "bob".to_owned(),
            count: 2,
        })
    );

    let unbounded = Syntax {
        finite_numbers: false,
        ..Syntax::STRICT
    };
    let raw_huge: RawJson = unbounded.from_str("[1e400]").expect("unbounded raw");
    assert_eq!(raw_huge.as_str(), "[1e400]");
    assert_eq!(
        raw_huge
            .decode::<Vec<f64>>(Syntax::STRICT)
            .unwrap_err()
            .reason,
        Reason::NonFiniteNumber
    );
}

#[test]
fn raw_json_rejects_unvalidated_strings_from_other_deserializers() {
    let direct_bad: Result<RawJson, serde::de::value::Error> =
        RawJson::deserialize("not json".into_deserializer());
    assert!(direct_bad.is_err());

    let direct_good: Result<RawJson, serde::de::value::Error> =
        RawJson::deserialize(r#"{"a":1}"#.into_deserializer());
    assert_eq!(direct_good.expect("valid raw").as_str(), r#"{"a":1}"#);

    let serde_json_bad = serde_json::from_str::<RawJson>(r#""not json""#);
    assert!(serde_json_bad.is_err());

    let serde_json_obj = serde_json::from_str::<RawJson>(r#"{"a":1}"#);
    assert!(serde_json_obj.is_err());

    let serde_json_nested = serde_json::from_str::<RawJson>(r#""{\"a\":1}""#).expect("nested");
    assert_eq!(serde_json_nested.as_str(), r#"{"a":1}"#);
}

#[test]
fn unterminated_escapes_and_many_keys_stay_fast() {
    let started = Instant::now();
    let unterminated = format!("\"{}", r#"\""#.repeat(32_768));
    assert!(validate(&unterminated).is_err());
    assert!(started.elapsed() < Duration::from_millis(500));

    let members: Vec<String> = (0..120_000)
        .map(|index| format!("\"k{index}\":{index}"))
        .collect();
    let text = format!("{{{}}}", members.join(","));
    let started = Instant::now();
    assert!(validate(&text).is_ok());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn number_errors_keep_their_priority_and_start_offset() {
    for text in [
        "1e400".to_owned(),
        "9".repeat(309),
        format!("-{}", "9".repeat(400)),
    ] {
        let input = format!("[ {text} ]");
        let invalid = Invalid::at(2, Reason::NonFiniteNumber);
        assert_eq!(validate(&input), Err(invalid.clone()));
        assert_eq!(from_str::<Vec<i64>>(&input), Err(invalid.clone()));
        assert_eq!(from_str::<Vec<f64>>(&input), Err(invalid.clone()));
        assert_eq!(
            from_str::<Vec<serde_json::Value>>(&input),
            Err(invalid.clone())
        );
        assert_eq!(from_str::<RawJson>(&input), Err(invalid));
    }
}

#[test]
fn permitting_infinity_does_not_relax_integer_ranges() {
    let loose = Syntax {
        finite_numbers: false,
        ..Syntax::STRICT
    };
    let input = "[ 1e400 ]";
    assert_eq!(loose.validate(input), Ok(()));
    assert_eq!(
        loose.from_str::<Vec<i64>>(input),
        Err(Invalid::at(2, Reason::ExpectedInteger))
    );
    assert!(loose.from_str::<Vec<f64>>(input).unwrap()[0].is_infinite());
}

#[test]
fn malformed_numbers_report_syntax_before_conversion() {
    for text in ["1e400.", "1e+", "01", "1.0e4x"] {
        let error = validate(text).unwrap_err();
        assert_eq!(error.reason, Reason::Syntax);
        assert_eq!(from_str::<i64>(text), Err(error.clone()));
        assert_eq!(from_str::<f64>(text), Err(error));
    }
}

#[test]
fn floats_keep_target_precision_and_signed_zero() {
    for input in [
        "-0",
        "-0.0",
        "-1e-500",
        "1.0000000596046448",
        "1.1754944e-38",
    ] {
        assert_eq!(
            from_str::<f32>(input).unwrap().to_bits(),
            input.parse::<f32>().unwrap().to_bits()
        );
        assert_eq!(
            from_str::<f64>(input).unwrap().to_bits(),
            input.parse::<f64>().unwrap().to_bits()
        );
    }
}

#[test]
fn dynamic_numbers_and_typed_integers_have_different_ranges() {
    for input in ["18446744073709551616", "-9223372036854775809", "1e308"] {
        assert_eq!(
            from_str::<serde_json::Value>(input).unwrap().as_f64(),
            input.parse::<f64>().ok()
        );
    }
    assert_eq!(
        from_str::<i8>("[3]").unwrap_err().reason,
        Reason::ExpectedInteger
    );
    assert_eq!(
        from_str::<u8>("256").unwrap_err().reason,
        Reason::ExpectedInteger
    );
    assert!(validate(&"9".repeat(308)).is_ok());
    assert!(validate(&format!("1{}", "0".repeat(308))).is_ok());
}

#[test]
fn escaped_duplicate_keys_have_the_same_error_in_every_read_path() {
    for length in [0, 1, 4, 8, 14, 15, 16, 128] {
        let mut prefix = String::from(r#"{"name":"a","#);
        for n in 0..length {
            write!(prefix, r#""k{n}":0,"#).unwrap();
        }
        let input = format!(r#"{prefix}"n\u0061me":"other"}}"#);
        let error = Invalid::at(prefix.len(), Reason::DuplicateKey("name".to_owned()));
        assert_eq!(validate(&input), Err(error.clone()));
        assert_eq!(from_str::<Record>(&input), Err(error.clone()));
        assert_eq!(from_str::<RawJson>(&input), Err(error.clone()));
        assert_eq!(from_str::<serde_json::Value>(&input), Err(error));
    }
}

#[test]
fn tuples_chars_and_floats() {
    assert_eq!(from_str::<(i32, i32)>("[1,2]"), Ok((1, 2)));
    assert!(from_str::<(i32, i32)>("[1,2,3]").is_err());
    assert!(from_str::<(i32, i32)>("[1]").is_err());
    assert_eq!(from_str::<char>(r#""a""#), Ok('a'));
    assert!(from_str::<char>(r#""ab""#).is_err());
    assert_eq!(
        from_str::<f32>("1e40").unwrap_err().reason,
        Reason::NonFiniteNumber
    );
}

#[test]
fn serde_json_value_and_raw_json_validation() {
    let value: serde_json::Value =
        from_str(r#"{"n":1,"arr":[true,null,"x"]}"#).expect("serde_json::Value");
    assert_eq!(value["n"], 1);
    assert_eq!(value["arr"][2], "x");

    let depth1 = Syntax {
        max_depth: 1,
        ..Syntax::STRICT
    };
    assert_eq!(
        depth1.from_str::<RawJson>("[[]]").unwrap_err().reason,
        Reason::Depth
    );
    assert_eq!(
        from_str::<RawJson>(r#"{"a":1,"a":2}"#).unwrap_err().reason,
        Reason::DuplicateKey("a".to_owned())
    );
}
