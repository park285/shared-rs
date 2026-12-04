use bytes::Bytes;
use http::{HeaderValue, Method, Request, StatusCode};
use iris_h3::{Client, ClientConfig, ClientOptions, QuicSettings};

use super::{API_KEY, Capped, Settings, Target, body_error, request_error};

const CA_REQUIRED: &str = "healthprobe: HEALTHCHECK_CA_CERT_FILE is required for https";
const IDENTITY_UNSUPPORTED: &str =
    "healthprobe: HEALTHCHECK_CLIENT_CERT_FILE and HEALTHCHECK_CLIENT_KEY_FILE are not supported";

fn config(settings: &Settings) -> Result<ClientConfig, String> {
    if settings.client_identity {
        return Err(IDENTITY_UNSUPPORTED.to_owned());
    }
    if settings.ca_file.is_empty() {
        return Err(CA_REQUIRED.to_owned());
    }
    let pem = std::fs::read(&settings.ca_file)
        .map_err(|error| format!("read H3 CA cert file: {error}"))?;
    let roots = iris_h3::parse_roots(&pem).map_err(|error| error.to_string())?;
    iris_h3::client_config(&roots, QuicSettings::STACK).map_err(|error| error.to_string())
}

pub async fn get(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
    settings: &Settings,
) -> Result<(StatusCode, Bytes), String> {
    let config = config(settings).map_err(|error| format!("client: {error}"))?;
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
) -> Result<(StatusCode, Bytes), String> {
    let mut message = Request::new(());
    *message.method_mut() = Method::GET;
    *message.uri_mut() = target.uri.clone();
    if let Some(key) = key {
        message.headers_mut().insert(API_KEY, key.clone());
    }
    let mut response = client
        .send(&message, &[])
        .await
        .map_err(|error| request_error(target, error))?;
    let mut capped = Capped::default();
    while let Some(chunk) = response
        .body
        .next()
        .await
        .map_err(|error| body_error(target, error))?
    {
        capped
            .push(&chunk)
            .map_err(|error| body_error(target, error))?;
    }
    Ok((response.head.status, capped.into_bytes()))
}
