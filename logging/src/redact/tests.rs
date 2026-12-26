use std::borrow::Cow;

use regex::Regex;

use super::{
    ASCII_FOLDS, Assignments, BEARER, CREDENTIAL_URL, Hidden, QUERY_SECRET, may_contain_folded,
    redact_diagnostic, replace,
};

fn unfiltered(text: &str) -> String {
    let mut redacted = Cow::Borrowed(text);
    redacted = replace(redacted, &BEARER, "${1}***REDACTED***");
    redacted = replace(redacted, &QUERY_SECRET, "${1}***REDACTED***");
    redacted = replace(redacted, &CREDENTIAL_URL, "${1}***REDACTED***@");
    Assignments::redact(&redacted, Hidden::Sensitive).unwrap_or_else(|| redacted.into_owned())
}

#[test]
fn only_the_listed_letters_fold_onto_ascii_letters() {
    let letter = Regex::new("(?i)^[a-z]$").expect("pattern");
    let mut buffer = [0; 4];
    let folded: Vec<char> = ('\u{80}'..=char::MAX)
        .filter(|candidate| letter.is_match(candidate.encode_utf8(&mut buffer)))
        .collect();
    assert_eq!(folded, ASCII_FOLDS);
}

#[test]
fn korean_text_without_a_needle_skips_the_patterns() {
    assert!(!may_contain_folded("사용자 로그인 완료", &["bearer"]));
    assert!(!may_contain_folded(
        "방 목록 ?page=2&정렬=최신",
        &["token", "secret"]
    ));
    assert!(may_contain_folded("인증 BEARER 값", &["bearer"]));
}

#[test]
fn the_prefilter_never_skips_a_pattern_match() {
    let samples = [
        "사용자 로그인 완료",
        "인증 헤더 Bearer abc.def-123 전송",
        "요청 https://h/p?token=비밀값&x=1",
        "요청 https://h/p?to\u{212A}en=hidden",
        "요청 https://h/p?\u{17F}ecret=hidden",
        "요청 https://h/p?api_\u{212A}ey=hidden;x=1",
        "주소 postgres://사용자:암호@db/app",
        "BEARER\tXYZ 키",
        "토큰=abc 그리고 password: 값",
        "'secret': 'top-secret-value' and 'api_key'='k123'",
    ];
    for text in samples {
        assert_eq!(redact_diagnostic(text), unfiltered(text), "{text}");
    }
    assert_eq!(
        redact_diagnostic("'secret': 'top-secret-value'"),
        "'secret': ***REDACTED***"
    );
}
