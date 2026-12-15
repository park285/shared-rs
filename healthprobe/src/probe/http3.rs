use bytes::Bytes;
use http::{HeaderValue, Method, Request};
use http_body_util::Empty;
use iris_h3::{Client, ClientConfig, QuicSettings};

use super::{
    API_KEY, BODY_LIMIT, Cause, ClientError, ClientKey, Error, Settings, TargetUrl, read_error,
    request_error, succeeded,
};

async fn config(settings: &Settings) -> Result<&ClientConfig, ClientError> {
    let build = || async {
        if settings.client_identity {
            return Err(ClientError::IdentityUnsupported);
        }
        let ca_file = settings.ca_file.clone().ok_or(ClientError::CaRequired)?;
        tokio::task::spawn_blocking(move || {
            let anchors = iris_h3::load_trust_anchors(&ca_file).map_err(ClientError::Tls)?;
            iris_h3::client_config(&anchors, QuicSettings::STACK).map_err(ClientError::Tls)
        })
        .await
        .unwrap_or_else(|error| match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Err(ClientError::Cancelled),
        })
    };
    settings.h3.get_or_try_init(build).await
}

pub async fn get(
    target: &TargetUrl,
    key: Option<&HeaderValue>,
    settings: &Settings,
) -> Result<Bytes, Error> {
    let config = config(settings).await.map_err(Error::Client)?;
    let client = settings.pool.get_or_create(
        ClientKey::new(
            target.host(),
            target.port_u16(),
            settings.server_name.as_deref(),
        ),
        config,
    );
    exchange(&client, target, key).await
}

async fn exchange(
    client: &Client,
    target: &TargetUrl,
    key: Option<&HeaderValue>,
) -> Result<Bytes, Error> {
    let mut message = Request::new(Empty::new());
    *message.method_mut() = Method::GET;
    *message.uri_mut() = target.uri().clone();
    if let Some(key) = key {
        message.headers_mut().insert(API_KEY, key.clone());
    }
    let response = client
        .send(message)
        .await
        .map_err(|error| request_error(target, Cause::Http3(error)))?;
    succeeded(target, response.head.status)?;
    httputil::read_limited(response.body, BODY_LIMIT)
        .await
        .map_err(|error| read_error(target, error, Cause::Http3))
}
