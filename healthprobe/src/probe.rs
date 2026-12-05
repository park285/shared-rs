mod error;
mod http1;
mod http3;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use envutil::{Env, Error as EnvError};
use http::uri::PathAndQuery;
use http::{HeaderName, HeaderValue, StatusCode, Uri};
use httputil::ReadError;
use iris_h3::{Client, ClientConfig};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio::time::Instant;

pub use error::{Cause, ClientError, Error, UrlError};

const CA_CERT_FILE_ENV: &str = "HEALTHCHECK_CA_CERT_FILE";
const SERVER_NAME_ENV: &str = "HEALTHCHECK_SERVER_NAME";
const CLIENT_CERT_FILE_ENV: &str = "HEALTHCHECK_CLIENT_CERT_FILE";
const CLIENT_KEY_FILE_ENV: &str = "HEALTHCHECK_CLIENT_KEY_FILE";
const API_KEY: HeaderName = HeaderName::from_static("x-api-key");
const BODY_LIMIT: u64 = 64 << 10;

pub struct Settings {
    ca_file: Option<PathBuf>,
    server_name: Option<String>,
    client_identity: bool,
    h3: OnceCell<ClientConfig>,
    opened: Mutex<Vec<Arc<Client>>>,
}

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, EnvError> {
        Ok(Self {
            ca_file: env.get(CA_CERT_FILE_ENV)?.map(PathBuf::from),
            server_name: env.get(SERVER_NAME_ENV)?,
            client_identity: env.get(CLIENT_CERT_FILE_ENV)?.is_some()
                || env.get(CLIENT_KEY_FILE_ENV)?.is_some(),
            h3: OnceCell::new(),
            opened: Mutex::default(),
        })
    }

    fn opened(&self, client: Arc<Client>) {
        self.opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(client);
    }

    pub async fn close(&self) {
        let opened = mem::take(&mut *self.opened.lock().unwrap_or_else(PoisonError::into_inner));
        let mut closing = JoinSet::new();
        for client in opened {
            closing.spawn(async move { client.close().await });
        }
        while closing.join_next().await.is_some() {}
    }
}

struct Target<'a> {
    shown: Cow<'a, str>,
    uri: Uri,
    host: String,
    port: u16,
    https: bool,
}

fn parse(raw: &str) -> Result<Target<'_>, UrlError> {
    let uri: Uri = raw.parse().map_err(UrlError::Parse)?;
    let https = match uri.scheme_str() {
        Some("http") => false,
        Some("https") => true,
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
    Ok(Target {
        shown: display_target(raw),
        host: bare.unwrap_or(host).to_owned(),
        port: uri.port_u16().unwrap_or(default_port),
        https,
        uri,
    })
}

fn without_userinfo(uri: Uri) -> Result<Uri, UrlError> {
    let Some((_, host)) = uri
        .authority()
        .and_then(|authority| authority.as_str().rsplit_once('@'))
    else {
        return Ok(uri);
    };
    let path = uri.path_and_query().map_or("/", PathAndQuery::as_str);
    let scheme = uri.scheme_str().unwrap_or_default();
    format!("{scheme}://{host}{path}")
        .parse()
        .map_err(UrlError::Parse)
}

pub fn display_target(raw: &str) -> Cow<'_, str> {
    let target = raw.trim();
    let (head, rest) = target.split_at(authority_start(target));
    let authority = if well_formed(target) {
        rest.find(['/', '?', '#']).map_or(rest, |end| &rest[..end])
    } else {
        rest
    };
    match authority.rfind('@') {
        Some(at) => Cow::Owned(format!("{head}{}", &rest[at + 1..])),
        None if target.len() == raw.len() => Cow::Borrowed(raw),
        None => Cow::Borrowed(target),
    }
}

fn well_formed(target: &str) -> bool {
    let Ok(uri) = target.parse::<Uri>() else {
        return false;
    };
    uri.authority().is_none_or(|authority| {
        let text = authority.as_str();
        let host = text.rsplit_once('@').map_or(text, |(_, host)| host);
        let after_literal = host.rsplit_once(']').map_or(host, |(_, rest)| rest);
        after_literal
            .rsplit_once(':')
            .is_none_or(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
    })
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

fn succeeded(target: &Target<'_>, status: StatusCode) -> Result<(), Error> {
    if status.is_success() {
        return Ok(());
    }
    Err(Error::Status {
        target: target.shown.clone().into_owned(),
        status,
    })
}

fn request_error(target: &Target<'_>, cause: Cause) -> Error {
    Error::Request {
        target: target.shown.clone().into_owned(),
        cause,
    }
}

fn read_error<E>(
    target: &Target<'_>,
    error: ReadError<E>,
    cause: impl FnOnce(E) -> Cause,
) -> Error {
    let cause = match error {
        ReadError::TooLarge { .. } => Cause::TooLarge,
        ReadError::Body(error) => cause(error),
    };
    body_error(target, cause)
}

fn body_error(target: &Target<'_>, cause: Cause) -> Error {
    Error::Body {
        target: target.shown.clone().into_owned(),
        cause,
    }
}

pub async fn fetch(
    raw: &str,
    key: Option<&HeaderValue>,
    settings: &Settings,
    deadline: Instant,
) -> Result<Bytes, Error> {
    let target = parse(raw).map_err(Error::Url)?;
    let exchange = async {
        if target.https {
            http3::get(&target, key, settings).await
        } else {
            http1::get(&target, key).await
        }
    };
    tokio::time::timeout_at(deadline, exchange)
        .await
        .map_err(|_| request_error(&target, Cause::Deadline))?
}
