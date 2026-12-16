mod error;
mod http1;
mod http3;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use envutil::{Env, Error as EnvError};
use http::uri::PathAndQuery;
use http::{HeaderName, HeaderValue, StatusCode, Uri};
use httputil::ReadError;
use iris_h3::{Client, ClientConfig, ClientEndpoint, ClientOptions};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio::time::Instant;

pub use error::{Cause, ClientError, Error, UrlError};

const CA_CERT_FILE_ENV: &str = "HEALTHCHECK_CA_CERT_FILE";
const SERVER_NAME_ENV: &str = "HEALTHCHECK_SERVER_NAME";
const CLIENT_CERT_FILE_ENV: &str = "HEALTHCHECK_CLIENT_CERT_FILE";
const CLIENT_KEY_FILE_ENV: &str = "HEALTHCHECK_CLIENT_KEY_FILE";
#[cfg(target_os = "linux")]
pub const SETTINGS_ENV: [&str; 4] = [
    CA_CERT_FILE_ENV,
    SERVER_NAME_ENV,
    CLIENT_CERT_FILE_ENV,
    CLIENT_KEY_FILE_ENV,
];
const API_KEY: HeaderName = HeaderName::from_static("x-api-key");
const BODY_LIMIT: u64 = 64 << 10;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClientKey {
    pub host: String,
    pub port: u16,
    pub server_name: Option<String>,
}

impl ClientKey {
    pub fn new(host: &str, port: u16, server_name: Option<&str>) -> Self {
        Self {
            host: host.to_owned(),
            port,
            server_name: server_name.map(str::to_owned),
        }
    }
}

type ClientMap = HashMap<ClientKey, Arc<Client>>;

#[derive(Debug, Default)]
pub struct ClientPool {
    clients: Mutex<ClientMap>,
    endpoint: Option<ClientEndpoint>,
}

impl ClientPool {
    pub fn get_or_create(&self, key: ClientKey, config: &ClientConfig) -> Arc<Client> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(clients.entry(key).or_insert_with_key(|key| {
            let options = ClientOptions {
                host: key.host.clone(),
                port: key.port,
                server_name: key.server_name.clone(),
                guard: None,
                handshake_timeout: None,
            };
            Arc::new(match &self.endpoint {
                Some(endpoint) => endpoint.client(config.clone(), options),
                None => Client::new(config.clone(), options),
            })
        }))
    }

    pub fn len(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub async fn close(&self) {
        let drained = mem::take(&mut *self.clients.lock().unwrap_or_else(PoisonError::into_inner));
        let mut closing = JoinSet::new();
        for client in drained.into_values() {
            closing.spawn(async move { client.close().await });
        }
        while closing.join_next().await.is_some() {}
    }
}

#[derive(Debug)]
pub struct Settings {
    ca_file: Option<PathBuf>,
    server_name: Option<String>,
    client_identity: bool,
    h3: OnceCell<ClientConfig>,
    pool: ClientPool,
}

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, EnvError> {
        Ok(Self {
            ca_file: env.path(CA_CERT_FILE_ENV),
            server_name: env.parse::<String>(SERVER_NAME_ENV)?,
            client_identity: env.parse::<String>(CLIENT_CERT_FILE_ENV)?.is_some()
                || env.parse::<String>(CLIENT_KEY_FILE_ENV)?.is_some(),
            h3: OnceCell::new(),
            pool: ClientPool::default(),
        })
    }

    pub(crate) fn with_endpoint(mut self, endpoint: Option<&ClientEndpoint>) -> Self {
        self.pool.endpoint = endpoint.cloned();
        self
    }

    pub const fn pool(&self) -> &ClientPool {
        &self.pool
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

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
        let uri: Uri = raw.parse().map_err(UrlError::Parse)?;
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

fn without_userinfo(uri: Uri) -> Result<Uri, UrlError> {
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
        return borrowed(raw, target);
    }
    let (head, rest) = target.split_at(authority_start(target));
    let Some(at) = userinfo_at(rest) else {
        return borrowed(raw, target);
    };
    Cow::Owned(format!("{head}{}", &rest[at + 1..]))
}

const fn borrowed<'a>(raw: &'a str, trimmed: &'a str) -> Cow<'a, str> {
    if trimmed.len() == raw.len() {
        Cow::Borrowed(raw)
    } else {
        Cow::Borrowed(trimmed)
    }
}

fn has_non_port_colon(authority: &str) -> bool {
    let after_literal = authority
        .rsplit_once(']')
        .map_or(authority, |(_, tail)| tail);
    after_literal
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.bytes().all(|byte| byte.is_ascii_digit()))
}

fn userinfo_at(rest: &str) -> Option<usize> {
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

fn authority_start(raw: &str) -> usize {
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

fn succeeded(target: &TargetUrl, status: StatusCode) -> Result<(), Error> {
    if status.is_success() {
        return Ok(());
    }
    Err(Error::Status {
        target: target.redacted().to_owned(),
        status,
    })
}

fn request_error(target: &TargetUrl, cause: Cause) -> Error {
    Error::Request {
        target: target.redacted().to_owned(),
        cause,
    }
}

fn read_error<E>(target: &TargetUrl, error: ReadError<E>, cause: impl FnOnce(E) -> Cause) -> Error {
    let cause = match error {
        ReadError::TooLarge { .. } => Cause::TooLarge,
        ReadError::Body(error) => cause(error),
    };
    body_error(target, cause)
}

fn body_error(target: &TargetUrl, cause: Cause) -> Error {
    Error::Body {
        target: target.redacted().to_owned(),
        cause,
    }
}

pub async fn fetch(
    raw: &str,
    key: Option<&HeaderValue>,
    settings: &Settings,
    deadline: Instant,
) -> Result<Bytes, Error> {
    let target = TargetUrl::parse(raw).map_err(Error::Url)?;
    let exchange = async {
        if target.is_https() {
            http3::get(&target, key, settings).await
        } else {
            http1::get(&target, key).await
        }
    };
    tokio::time::timeout_at(deadline, exchange)
        .await
        .map_err(|_| request_error(&target, Cause::Deadline))?
}
