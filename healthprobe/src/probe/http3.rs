use bytes::Bytes;
use http::{HeaderValue, Method, Request, StatusCode};
use iris_h3::{Client, ClientConfig, ClientOptions, QuicSettings};

use super::{
    API_KEY, BODY_LIMIT, Cause, ClientError, Error, Settings, Target, read_error, request_error,
};

fn config(settings: &Settings) -> Result<ClientConfig, ClientError> {
    if settings.client_identity {
        return Err(ClientError::IdentityUnsupported);
    }
    let ca_file = settings.ca_file.as_ref().ok_or(ClientError::CaRequired)?;
    let pem = std::fs::read(ca_file).map_err(ClientError::ReadCa)?;
    let roots = iris_h3::parse_roots(&pem).map_err(ClientError::Tls)?;
    iris_h3::client_config(&roots, QuicSettings::STACK).map_err(ClientError::Tls)
}

pub async fn get(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
    settings: &Settings,
) -> Result<(StatusCode, Bytes), Error> {
    let config = config(settings).map_err(Error::Client)?;
    let client = Client::new(
        config,
        ClientOptions {
            host: target.host.clone(),
            port: target.port,
            server_name: settings.server_name.clone(),
            guard: None,
            handshake_timeout: None,
        },
    );
    let outcome = exchange(&client, target, key).await;
    client.close().await;
    outcome
}

async fn exchange(
    client: &Client,
    target: &Target<'_>,
    key: Option<&HeaderValue>,
) -> Result<(StatusCode, Bytes), Error> {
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
    let bytes = httputil::read_limited(response.body, BODY_LIMIT)
        .await
        .map_err(|error| read_error(target, error, Cause::Http3))?;
    Ok((response.head.status, bytes))
}
