mod http1;
mod http3;
#[cfg(test)]
mod tests;

use std::fmt::Display;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Uri};
use tokio::time::Instant;

use crate::Lookup;

const CA_CERT_FILE_ENV: &str = "HEALTHCHECK_CA_CERT_FILE";
const SERVER_NAME_ENV: &str = "HEALTHCHECK_SERVER_NAME";
const CLIENT_CERT_FILE_ENV: &str = "HEALTHCHECK_CLIENT_CERT_FILE";
const CLIENT_KEY_FILE_ENV: &str = "HEALTHCHECK_CLIENT_KEY_FILE";
const API_KEY: HeaderName = HeaderName::from_static("x-api-key");
const BODY_LIMIT: usize = 64 << 10;
const BODY_TOO_LARGE: &str = "healthprobe: response body exceeds limit";

pub struct Settings {
    ca_file: String,
    server_name: String,
    client_identity: bool,
}

impl Settings {
    pub fn from_env(env: &Lookup<'_>) -> Self {
        let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
        Self {
            ca_file: env(CA_CERT_FILE_ENV).unwrap_or_default(),
            server_name: env(SERVER_NAME_ENV).unwrap_or_default(),
            client_identity: set(CLIENT_CERT_FILE_ENV) || set(CLIENT_KEY_FILE_ENV),
        }
    }
}

struct Target<'a> {
    raw: &'a str,
    uri: Uri,
    host: String,
    port: u16,
    https: bool,
}

fn parse(raw: &str) -> Result<Target<'_>, String> {
    let uri: Uri = raw.parse().map_err(|error| format!("parse url: {error}"))?;
    let https = match uri.scheme_str() {
        Some("http") => false,
        Some("https") => true,
        other => {
            return Err(format!(
                "unsupported url scheme: {}",
                other.unwrap_or_default()
            ));
        }
    };
    let host = uri
        .host()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "url missing host".to_owned())?;
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    let default_port = if https { 443 } else { 80 };
    Ok(Target {
        raw,
        host: bare.unwrap_or(host).to_owned(),
        port: uri.port_u16().unwrap_or(default_port),
        https,
        uri,
    })
}

#[derive(Default)]
struct Capped(Vec<u8>);

impl Capped {
    fn push(&mut self, chunk: &[u8]) -> Result<(), &'static str> {
        if self.0.len() + chunk.len() > BODY_LIMIT {
            return Err(BODY_TOO_LARGE);
        }
        self.0.extend_from_slice(chunk);
        Ok(())
    }

    fn into_bytes(self) -> Bytes {
        Bytes::from(self.0)
    }
}

fn request_error(target: &Target<'_>, error: impl Display) -> String {
    format!("request {}: {error}", target.raw)
}

fn body_error(target: &Target<'_>, error: impl Display) -> String {
    format!("read body {}: {error}", target.raw)
}

pub async fn fetch(
    raw: &str,
    key: Option<&HeaderValue>,
    settings: &Settings,
    deadline: Instant,
) -> Result<Bytes, String> {
    let target = parse(raw).map_err(|error| format!("validate url: {error}"))?;
    let exchange = async {
        if target.https {
            http3::get(&target, key, settings).await
        } else {
            http1::get(&target, key).await
        }
    };
    let (status, body) = tokio::time::timeout_at(deadline, exchange)
        .await
        .map_err(|_| request_error(&target, "deadline exceeded"))??;
    if !status.is_success() {
        return Err(format!("{raw} status: {}", status.as_u16()));
    }
    Ok(body)
}
