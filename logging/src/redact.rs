use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::Policy;

#[cfg(test)]
mod tests;

pub const REDACTED: &str = "***REDACTED***";

const SENSITIVE_KEYS: [&str; 21] = [
    "token",
    "bot_token",
    "access_token",
    "refresh_token",
    "password",
    "pwd",
    "passwd",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
    "private_key",
    "secret_key",
    "authorization",
    "proxy_authorization",
    "auth_header",
    "cookie",
    "webhook_url",
    "database_url",
    "postgres_dsn",
    "connection_url",
];
const SENSITIVE_SUFFIXES: [&str; 8] = [
    "_token",
    "_secret",
    "_password",
    "_pwd",
    "_passwd",
    "_api_key",
    "_private_key",
    "_secret_key",
];
const HEADER_KEYS: [&str; 4] = [
    "authorization",
    "proxy_authorization",
    "auth_header",
    "cookie",
];
const BROAD_KEY: &str = "key";
const SECRET_PREFIXES: [&str; 19] = [
    "sk_",
    "pk_live",
    "pk_test",
    "rk_live",
    "rk_test",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxr-",
    "akia",
    "asia",
    "aiza",
    "eyj",
];
const SECRET_VALUES: [&str; 10] = [
    "access-token",
    "access_token",
    "api-key",
    "api_key",
    "private-key",
    "private_key",
    "refresh-token",
    "refresh_token",
    "secret-key",
    "secret_key",
];
const SECRET_MIN_BYTES: usize = 24;
const SECRET_PROBE_BYTES: usize = 64;
const VALUE_DELIMITERS: &[u8] = b" \t\r\n,;&";
const ASCII_FOLDS: [char; 2] = ['\u{17F}', '\u{212A}'];

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| compile(r"(?i)(?-u:\b)(bearer[\t\n\f\r ]+)[A-Za-z0-9._~+/=-]+"));
static QUERY_SECRET: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?i)([?&;](?:key|api_key|apikey|token|password|pwd|passwd|client_secret|secret|private_key|secret_key)=)[^&\t\n\f\r ]+",
    )
});
static CREDENTIAL_URL: LazyLock<Regex> =
    LazyLock::new(|| compile(r"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://)[^/@\t\n\f\r ]+@"));

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("redaction pattern compiles")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyClass {
    Masked,
    Broad,
    Plain,
}

impl KeyClass {
    pub fn of(key: &str, policy: Policy) -> Self {
        let normalized = normalize_key(key);
        if is_masked(&normalized, policy) || masked_group(key, policy) {
            return Self::Masked;
        }
        let leaf = key
            .rsplit_once('.')
            .map_or(normalized, |(_, leaf)| normalize_key(leaf));
        if leaf == BROAD_KEY {
            Self::Broad
        } else {
            Self::Plain
        }
    }

    pub fn hides_rendered(self, rendered: &str) -> bool {
        self == Self::Broad
            && (is_secret_like(rendered) || quoted_literals(rendered).any(is_secret_like))
    }

    pub fn sanitize(self, value: &str) -> Cow<'_, str> {
        match self {
            Self::Masked => Cow::Borrowed(REDACTED),
            Self::Broad if is_secret_like(value) => Cow::Borrowed(REDACTED),
            Self::Broad | Self::Plain => redact_diagnostic(value),
        }
    }
}

pub fn redact_diagnostic(text: &str) -> Cow<'_, str> {
    redact_with(Cow::Borrowed(text), Hidden::Sensitive)
}

pub fn redact_message(text: String) -> String {
    redact_with(Cow::Owned(text), Hidden::Sensitive).into_owned()
}

pub fn redact_rendered(text: &str, policy: Policy) -> Cow<'_, str> {
    redact_with(Cow::Borrowed(text), Hidden::Rendered(policy))
}

#[derive(Clone, Copy)]
enum Hidden {
    Sensitive,
    Rendered(Policy),
}

impl Hidden {
    fn hides(self, normalized: &str) -> bool {
        match self {
            Self::Sensitive => is_sensitive(normalized),
            Self::Rendered(policy) => is_masked(normalized, policy) || normalized == BROAD_KEY,
        }
    }
}

fn is_masked(normalized: &str, policy: Policy) -> bool {
    policy.privacy_keys.contains(&normalized) || is_sensitive(normalized)
}

fn masked_group(key: &str, policy: Policy) -> bool {
    key.contains('.')
        && key
            .split('.')
            .any(|segment| is_masked(&normalize_key(segment), policy))
}

fn lowercase(letter: char) -> char {
    match letter {
        '\u{130}' => 'i',
        letter => letter.to_lowercase().next().unwrap_or(letter),
    }
}

fn lower(text: &str) -> String {
    text.chars().map(lowercase).collect()
}

fn redact_with(mut redacted: Cow<'_, str>, hidden: Hidden) -> Cow<'_, str> {
    let mut has_ws = false;
    let mut has_eq = false;
    let mut has_colon = false;
    let mut has_query = false;
    let mut has_at = false;
    let mut has_non_ascii = false;
    for &byte in redacted.as_bytes() {
        match byte {
            b' ' | b'\t' | b'\n' | b'\r' | 0x0c => has_ws = true,
            b'=' => has_eq = true,
            b':' => has_colon = true,
            b'?' | b'&' | b';' => has_query = true,
            b'@' => has_at = true,
            0x80.. => has_non_ascii = true,
            _ => {}
        }
    }
    if (has_ws || has_non_ascii) && may_contain_folded(&redacted, &["bearer"]) {
        redacted = replace(redacted, &BEARER, "${1}***REDACTED***");
    }
    if has_query && has_eq {
        redacted = replace(redacted, &QUERY_SECRET, "${1}***REDACTED***");
    }
    if has_at && has_colon && redacted.contains("://") {
        redacted = replace(redacted, &CREDENTIAL_URL, "${1}***REDACTED***@");
    }
    if !has_colon && !has_eq {
        return redacted;
    }
    match Assignments::redact(&redacted, hidden) {
        Some(masked) => Cow::Owned(masked),
        None => redacted,
    }
}

fn replace<'a>(text: Cow<'a, str>, pattern: &Regex, with: &str) -> Cow<'a, str> {
    let replaced = match pattern.replace_all(&text, with) {
        Cow::Owned(replaced) => Some(replaced),
        Cow::Borrowed(_) => None,
    };
    replaced.map_or(text, Cow::Owned)
}

fn may_contain_folded(text: &str, needles: &[&str]) -> bool {
    text.contains(ASCII_FOLDS)
        || needles.iter().any(|needle| {
            text.as_bytes()
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
        })
}

pub fn normalize_key(key: &str) -> Cow<'_, str> {
    let key = key.trim();
    if key
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Cow::Borrowed(key);
    }
    let mut normalized = String::with_capacity(key.len());
    normalized.extend(key.chars().map(|letter| match lowercase(letter) {
        '-' | '.' | ' ' => '_',
        other => other,
    }));
    Cow::Owned(normalized)
}

fn is_sensitive(normalized: &str) -> bool {
    !normalized.is_empty()
        && (SENSITIVE_KEYS.contains(&normalized)
            || SENSITIVE_SUFFIXES
                .iter()
                .any(|suffix| normalized.ends_with(suffix)))
}

fn is_secret_like(value: &str) -> bool {
    let trimmed = value.trim();
    let exact =
        trimmed.len() <= SECRET_PROBE_BYTES && SECRET_VALUES.contains(&lower(trimmed).as_str());
    exact || has_secret_prefix(value) || is_high_entropy(value)
}

fn has_secret_prefix(value: &str) -> bool {
    let head = lower(&value[..value.floor_char_boundary(SECRET_PROBE_BYTES)]);
    SECRET_PREFIXES
        .iter()
        .any(|prefix| head.starts_with(prefix))
}

fn is_high_entropy(value: &str) -> bool {
    if value.len() < SECRET_MIN_BYTES {
        return false;
    }
    let mut classes = [false; 3];
    for byte in value.bytes() {
        match byte {
            b'a'..=b'z' => classes[0] = true,
            b'A'..=b'Z' => classes[1] = true,
            b'0'..=b'9' => classes[2] = true,
            b'_' | b'-' | b'.' | b'+' | b'/' | b'=' => {}
            _ => return false,
        }
    }
    classes == [true; 3]
}

struct Assignments<'a> {
    text: &'a str,
    hidden: Hidden,
    masked: Option<String>,
    written: usize,
}

impl<'a> Assignments<'a> {
    fn redact(text: &'a str, hidden: Hidden) -> Option<String> {
        let mut scan = Self {
            text,
            hidden,
            masked: None,
            written: 0,
        };
        let mut index = 0;
        while index < text.len() {
            index = scan.step(index);
        }
        let mut masked = scan.masked?;
        masked.push_str(&text[scan.written..]);
        Some(masked)
    }

    fn step(&mut self, separator: usize) -> usize {
        let bytes = self.text.as_bytes();
        let next = separator + 1;
        if !matches!(bytes[separator], b':' | b'=') {
            return next;
        }
        let key = normalize_key(key_before(self.text, separator));
        if !self.hidden.hides(&key) {
            return next;
        }
        let (start, end) = value_after(bytes, next, HEADER_KEYS.contains(&&*key));
        if start == end {
            return next;
        }
        let masked = self
            .masked
            .get_or_insert_with(|| String::with_capacity(self.text.len()));
        masked.push_str(&self.text[self.written..start]);
        masked.push_str(REDACTED);
        self.written = end;
        end
    }
}

fn key_before(text: &str, separator: usize) -> &str {
    let bytes = text.as_bytes();
    let mut end = separator;
    while end > 0 && matches!(bytes[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    if end > 0 && matches!(bytes[end - 1], b'"' | b'\'') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && is_key_byte(bytes[start - 1]) {
        start -= 1;
    }
    &text[start..end]
}

const fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
}

fn value_after(bytes: &[u8], from: usize, header: bool) -> (usize, usize) {
    let start = from
        + bytes[from..]
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
    if start == bytes.len() {
        return (start, start);
    }
    if matches!(bytes[start], b'"' | b'\'') {
        return (start, quoted_end(bytes, start));
    }
    if header {
        return (
            start,
            end_of(bytes, start, |byte| matches!(byte, b'\r' | b'\n')),
        );
    }
    (
        start,
        end_of(bytes, start, |byte| VALUE_DELIMITERS.contains(byte)),
    )
}

fn quoted_literals(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let mut from = 0;
    std::iter::from_fn(move || {
        let open = from + bytes[from..].iter().position(|byte| *byte == b'"')?;
        from = quoted_end(bytes, open);
        let close = if from > open + 1 && bytes[from - 1] == b'"' {
            from - 1
        } else {
            from
        };
        Some(&text[open + 1..close])
    })
}

fn end_of(bytes: &[u8], start: usize, stop: impl Fn(&u8) -> bool) -> usize {
    bytes[start..]
        .iter()
        .position(stop)
        .map_or(bytes.len(), |offset| start + offset)
}

const fn quoted_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut end = start + 1;
    while end < bytes.len() {
        if bytes[end] == b'\\' && end + 1 < bytes.len() {
            end += 2;
        } else if bytes[end] == quote {
            return end + 1;
        } else {
            end += 1;
        }
    }
    bytes.len()
}
