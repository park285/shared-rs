use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderValue, Method, Request};
use iris_h3::{Client, ClientConfig, ClientOptions, QuicSettings};

use super::{
    API_KEY, BODY_LIMIT, Cause, ClientError, Error, Settings, Target, read_error, request_error,
    succeeded,
};

async fn config(settings: &Settings) -> Result<ClientConfig, ClientError> {
    if settings.client_identity {
        return Err(ClientError::IdentityUnsupported);
    }
    let ca_file = settings.ca_file.clone().ok_or(ClientError::CaRequired)?;
    let build = || async move {
        tokio::task::spawn_blocking(move || {
            let roots = iris_h3::load_roots(&ca_file).map_err(ClientError::Tls)?;
            iris_h3::client_config(&roots, QuicSettings::STACK).map_err(ClientError::Tls)
        })
        .await
        .unwrap_or_else(|error| match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Err(ClientError::Cancelled),
        })
    };
    settings.h3.get_or_try_init(build).await.cloned()
}

pub async fn get(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
    settings: &Settings,
) -> Result<Bytes, Error> {
    let config = config(settings).await.map_err(Error::Client)?;
    let client = Arc::new(Client::new(
        config,
        ClientOptions {
            host: target.host.clone(),
            port: target.port,
            server_name: settings.server_name.clone(),
            guard: None,
            handshake_timeout: None,
        },
    ));
    settings.opened(Arc::clone(&client));
    exchange(&client, target, key).await
}

async fn exchange(
    client: &Client,
    target: &Target<'_>,
    key: Option<&HeaderValue>,
) -> Result<Bytes, Error> {
    let mut message = Request::new(());
    *message.method_mut() = Method::GET;
    *message.uri_mut() = target.uri.clone();
    if let Some(key) = key {
        message.headers_mut().insert(API_KEY, key.clone());
    }
    let response = client
        .send(&message, &[])
        .await
        .map_err(|error| request_error(target, Cause::Http3(error)))?;
    succeeded(target, response.head.status)?;
    httputil::read_limited(response.body, BODY_LIMIT)
        .await
        .map_err(|error| read_error(target, error, Cause::Http3))
}
