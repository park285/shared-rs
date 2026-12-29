use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::mask::credentials;

static PATTERNS: LazyLock<[(Regex, &str); 3]> = LazyLock::new(|| {
    let compile = |pattern| Regex::new(pattern).expect("pattern");
    [
        (
            compile(r"(?i)(?-u:\b)(bearer[\t\n\f\r ]+)[A-Za-z0-9._~+/=-]+"),
            "${1}***REDACTED***",
        ),
        (
            compile(
                r"(?i)([?&;](?:key|api_key|apikey|token|password|pwd|passwd|client_secret|secret|private_key|secret_key)=)[^&\t\n\f\r ]+",
            ),
            "${1}***REDACTED***",
        ),
        (
            compile(r"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://)[^/@\t\n\f\r ]+@"),
            "${1}***REDACTED***@",
        ),
    ]
});

const PIECES: [&str; 47] = [
    "bearer",
    "BEARER",
    "Bearer",
    "token",
    "to\u{212A}en",
    "\u{17F}ecret",
    "secret",
    "SECRET_KEY",
    "api_\u{212A}ey",
    "client_secret",
    "key",
    "pwd",
    "passwd",
    "?",
    "&",
    ";",
    "=",
    " ",
    "\t",
    "\n",
    "\u{b}",
    "\u{c}",
    "\r",
    "://",
    ":",
    "/",
    "@",
    "http",
    "a",
    "Z",
    "9",
    "_",
    "-",
    "+",
    ".",
    "~",
    "\u{17F}",
    "\u{212A}",
    "\u{130}",
    "한글",
    "비밀",
    "\u{a0}",
    "\"",
    "'",
    "\\",
    ",",
    "x",
];

fn by_patterns(text: &str) -> String {
    PATTERNS
        .iter()
        .fold(text.to_owned(), |text, (pattern, with)| {
            pattern.replace_all(&text, *with).into_owned()
        })
}

fn assert_same(text: &str) {
    assert_eq!(
        credentials(Cow::Borrowed(text)),
        by_patterns(text),
        "{text:?}"
    );
}

#[test]
fn known_credentials_are_masked_like_the_patterns() {
    for text in [
        "사용자 로그인 완료",
        "인증 헤더 Bearer abc.def-123 전송",
        "BEARER\tXYZ 키",
        "forbearer abc",
        "bearer bearer bearer",
        "요청 https://h/p?token=비밀값&x=1",
        "요청 https://h/p?to\u{212A}en=hidden",
        "요청 https://h/p?\u{17F}ecret=hidden",
        "요청 https://h/p?api_\u{212A}ey=hidden;x=1",
        "?key=&token=a;secret=b&pwd=",
        "주소 postgres://사용자:암호@db/app",
        "a://b://c@d://e@",
        "x_ab://u@h x_a.b://u@h",
        "x\u{17F}://u@h \u{17F}://u@h",
        "http://u@a@b",
    ] {
        assert_same(text);
    }
}

#[test]
fn arbitrary_text_is_masked_like_the_patterns() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).expect("fits") % bound
    };
    let mut masked = 0;
    for _ in 0..60_000 {
        let text: String = (0..=below(14))
            .map(|_| PIECES[below(PIECES.len())])
            .collect();
        assert_same(&text);
        masked += usize::from(text != by_patterns(&text));
    }
    assert!(masked > 1_000, "only {masked} samples held a credential");
}
