use std::time::{Duration, Instant};

use super::validate;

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
fn refuses_ambiguous_or_malformed_json() {
    let too_deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
    let huge = "1".repeat(400);
    let huge_negative = format!("-{}", "9".repeat(310));
    for input in [
        "",
        " ",
        r#"{"a":1,"a":2}"#,
        r#"{"a":1,"\u0061":2}"#,
        r#"[{"x":1},{"x":2,"x":3}]"#,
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
        too_deep.as_str(),
        huge.as_str(),
        huge_negative.as_str(),
    ] {
        assert!(validate(input).is_err(), "accepted {input:?}");
    }
}

#[test]
fn unterminated_escapes_fail_fast() {
    let started = Instant::now();
    let unterminated = format!("\"{}", r#"\""#.repeat(32_768));
    assert!(validate(&unterminated).is_err());
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn many_keys_stay_near_linear() {
    const COUNT: usize = 120_000;
    let members: Vec<String> = (0..COUNT)
        .map(|index| format!("\"k{index}\":{index}"))
        .collect();
    let text = format!("{{{}}}", members.join(","));
    let started = Instant::now();
    assert!(validate(&text).is_ok());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn numbers_follow_the_json_grammar_and_stay_finite() {
    let mut seeds = vec![
        "-0".to_owned(),
        "\t9007199254740993\r".to_owned(),
        "1.500e+02".to_owned(),
        "1e400".to_owned(),
        "9".repeat(320),
        "1 2".to_owned(),
        "01".to_owned(),
        "0\u{0}".to_owned(),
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
        let want = grammar(lexeme) && lexeme.parse::<f64>().is_ok_and(f64::is_finite);
        assert_eq!(validate(&raw).is_ok(), want, "{raw:?}");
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
