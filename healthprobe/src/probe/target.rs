use std::borrow::Cow;

use http::Uri;
use http::uri::PathAndQuery;

use super::error::UrlError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetUrl {
    uri: Uri,
    host: String,
    port: u16,
    https: bool,
    redacted: String,
}

impl TargetUrl {
    pub fn parse(raw: &str) -> Result<Self, UrlError> {
        if raw.contains('#') {
            return Err(UrlError::Fragment);
        }
        let uri: Uri = raw.parse()?;
        let https = match uri.scheme_str() {
            Some(scheme) if scheme.eq_ignore_ascii_case("http") => false,
            Some(scheme) if scheme.eq_ignore_ascii_case("https") => true,
            other => return Err(UrlError::Scheme(other.unwrap_or_default().to_owned())),
        };
        let uri = without_userinfo(uri)?;
        let host = uri
            .host()
            .filter(|host| !host.is_empty())
            .ok_or(UrlError::MissingHost)?;
        let bare = host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'));
        let default_port = if https { 443 } else { 80 };
        let redacted = redact_raw_target(raw).into_owned();
        Ok(Self {
            host: bare.unwrap_or(host).to_owned(),
            port: uri.port_u16().unwrap_or(default_port),
            https,
            redacted,
            uri,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port_u16(&self) -> u16 {
        self.port
    }

    pub const fn is_https(&self) -> bool {
        self.https
    }

    pub fn path_and_query(&self) -> &str {
        self.uri.path_and_query().map_or("/", PathAndQuery::as_str)
    }

    pub fn redacted(&self) -> &str {
        &self.redacted
    }

    pub(crate) const fn uri(&self) -> &Uri {
        &self.uri
    }
}

pub(super) fn without_userinfo(uri: Uri) -> Result<Uri, UrlError> {
    let Some((_, host)) = uri
        .authority()
        .and_then(|authority| authority.as_str().rsplit_once('@'))
    else {
        return Ok(uri);
    };
    let path = uri.path_and_query().map_or("", PathAndQuery::as_str);
    let scheme = uri.scheme_str().unwrap_or_default();
    format!("{scheme}://{host}{path}")
        .parse()
        .map_err(UrlError::Parse)
}

pub fn redact_raw_target(raw: &str) -> Cow<'_, str> {
    let target = raw.trim();
    if target.starts_with('/') && !target.starts_with("//") {
        return Cow::Borrowed(target);
    }
    let (head, rest) = target.split_at(authority_start(target));
    let Some(at) = userinfo_at(rest) else {
        return Cow::Borrowed(target);
    };
    Cow::Owned(format!("{head}{}", &rest[at + 1..]))
}

pub(super) fn has_non_port_colon(authority: &str) -> bool {
    let after_literal = authority
        .rsplit_once(']')
        .map_or(authority, |(_, tail)| tail);
    after_literal
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(super) fn userinfo_at(rest: &str) -> Option<usize> {
    let before_slash = rest.split('/').next().unwrap_or(rest);
    let before_qf = before_slash
        .split(['?', '#'])
        .next()
        .unwrap_or(before_slash);
    if let Some(at) = before_qf.rfind('@') {
        return Some(at);
    }
    if !has_non_port_colon(before_qf) {
        return None;
    }
    let first_at = before_slash.find('@')?;
    let after_first = &before_slash[first_at + 1..];
    let end = after_first
        .find(['?', '#'])
        .map_or(before_slash.len(), |offset| first_at + 1 + offset);
    before_slash[..end].rfind('@')
}

pub(super) fn authority_start(raw: &str) -> usize {
    if raw.starts_with("//") {
        return 2;
    }
    let scheme = raw
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')))
        .unwrap_or(raw.len());
    if scheme > 0 && raw[scheme..].starts_with("://") {
        scheme + "://".len()
    } else {
        0
    }
}
