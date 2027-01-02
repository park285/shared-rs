use std::borrow::Cow;
use std::ops::Range;

pub const REDACTED: &str = "***REDACTED***";

const BEARER: &[u8] = b"bearer";
const SCHEME_END: &str = "://";
const QUERY_KEYS: [&str; 11] = [
    "key",
    "api_key",
    "apikey",
    "token",
    "password",
    "pwd",
    "passwd",
    "client_secret",
    "secret",
    "private_key",
    "secret_key",
];

type Finder = fn(&str, usize) -> Option<Range<usize>>;

pub fn credentials(text: Cow<'_, str>) -> Cow<'_, str> {
    let finders: [Finder; 3] = [bearer_token, query_secret, url_credentials];
    finders.into_iter().fold(text, |text, find| {
        let masked = mask(&text, find);
        masked.map_or(text, Cow::Owned)
    })
}

fn mask(text: &str, find: Finder) -> Option<String> {
    let mut secret = find(text, 0)?;
    let mut masked = String::with_capacity(text.len());
    let mut written = 0;
    loop {
        masked.push_str(&text[written..secret.start]);
        masked.push_str(REDACTED);
        written = secret.end;
        let Some(next) = find(text, written) else {
            masked.push_str(&text[written..]);
            return Some(masked);
        };
        secret = next;
    }
}

fn bearer_token(text: &str, from: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut at = from;
    loop {
        let start = at
            + bytes[at..]
                .windows(BEARER.len())
                .position(|window| window.eq_ignore_ascii_case(BEARER))?;
        at = start + BEARER.len();
        let token = end_of(bytes, at, |byte| !byte.is_ascii_whitespace());
        let end = text[token..]
            .find(|letter| !is_token_char(letter))
            .map_or(text.len(), |length| token + length);
        if token > at && end > token && is_word_boundary(bytes, start) {
            return Some(token..end);
        }
    }
}

fn query_secret(text: &str, from: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut at = from;
    loop {
        at += 1 + bytes[at..]
            .iter()
            .position(|byte| matches!(byte, b'?' | b'&' | b';'))?;
        let Some(start) = QUERY_KEYS
            .iter()
            .find_map(|key| after_assignment(&text[at..], key))
            .map(|length| at + length)
        else {
            continue;
        };
        let end = end_of(bytes, start, |byte| {
            *byte == b'&' || byte.is_ascii_whitespace()
        });
        if end > start {
            return Some(start..end);
        }
    }
}

fn after_assignment(text: &str, key: &str) -> Option<usize> {
    let mut letters = text.char_indices();
    for expected in key.chars() {
        let (_, letter) = letters.next()?;
        if ascii_fold(letter) != expected {
            return None;
        }
    }
    match letters.next()? {
        (index, '=') => Some(index + 1),
        _ => None,
    }
}

fn url_credentials(text: &str, from: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut at = from;
    loop {
        let colon = at + text[at..].find(SCHEME_END)?;
        let start = colon + SCHEME_END.len();
        let end = end_of(bytes, start, |byte| {
            matches!(byte, b'/' | b'@') || byte.is_ascii_whitespace()
        });
        if end > start && bytes.get(end) == Some(&b'@') && ends_with_scheme(text, from, colon) {
            return Some(start..end);
        }
        at = start;
    }
}

fn ends_with_scheme(text: &str, from: usize, colon: usize) -> bool {
    text[from..colon]
        .char_indices()
        .rev()
        .take_while(|(_, letter)| {
            let folded = ascii_fold(*letter);
            folded.is_ascii_alphanumeric() || matches!(folded, '+' | '.' | '-')
        })
        .any(|(index, letter)| {
            ascii_fold(letter).is_ascii_alphabetic()
                && is_word_boundary(text.as_bytes(), from + index)
        })
}

const fn is_token_char(letter: char) -> bool {
    ascii_fold(letter).is_ascii_alphanumeric()
        || matches!(letter, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

const fn ascii_fold(letter: char) -> char {
    match letter {
        '\u{17F}' => 's',
        '\u{212A}' => 'k',
        other => other.to_ascii_lowercase(),
    }
}

fn is_word_boundary(bytes: &[u8], index: usize) -> bool {
    let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let before = index.checked_sub(1).and_then(|index| bytes.get(index));
    before.is_some_and(is_word) != bytes.get(index).is_some_and(is_word)
}

pub(super) fn end_of(bytes: &[u8], start: usize, stop: impl Fn(&u8) -> bool) -> usize {
    bytes[start..]
        .iter()
        .position(stop)
        .map_or(bytes.len(), |offset| start + offset)
}
