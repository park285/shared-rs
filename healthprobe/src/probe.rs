mod error;
mod exchange;
mod http1;
mod http3;
mod settings;
mod target;
#[cfg(test)]
mod tests;

use bytes::Bytes;
use http::HeaderValue;
use tokio::time::Instant;

pub use error::{Cause, ClientError, Error, UrlError};
use exchange::request_error;
#[cfg(target_os = "linux")]
pub use settings::SETTINGS_ENV;
pub use settings::{ClientKey, ClientPool, Settings};
pub use target::{TargetUrl, redact_raw_target};

pub async fn fetch(
    raw: &str,
    key: Option<&HeaderValue>,
    settings: &Settings,
    deadline: Instant,
) -> Result<Bytes, Error> {
    let target = TargetUrl::parse(raw)?;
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
