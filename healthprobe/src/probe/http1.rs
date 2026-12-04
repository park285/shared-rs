use std::mem::DropGuard;

use bytes::Bytes;
use http::header::HOST;
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::{API_KEY, Capped, Target, body_error, request_error};

fn request(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
) -> Result<Request<Empty<Bytes>>, String> {
    let path = target
        .uri
        .path_and_query()
        .map_or("/", |path| path.as_str());
    let authority = target
        .uri
        .authority()
        .map_or("", |authority| authority.as_str());
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(HOST, host);
    if let Some(key) = key {
        builder = builder.header(API_KEY, key.clone());
    }
    builder
        .body(Empty::new())
        .map_err(|error| format!("build request: {error}"))
}

pub async fn get(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
) -> Result<(StatusCode, Bytes), String> {
    let message = request(target, key)?;
    let failed = |error: &dyn std::fmt::Display| request_error(target, error);
    let stream = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|error| failed(&error))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| failed(&error))?;
    let _driver = DropGuard::new(
        tokio::spawn(async move {
            let _ = connection.await;
        }),
        |task| task.abort(),
    );
    let response = sender
        .send_request(message)
        .await
        .map_err(|error| failed(&error))?;
    let (parts, mut body) = response.into_parts();
    let mut capped = Capped::default();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| body_error(target, error))?;
        if let Ok(data) = frame.into_data() {
            capped
                .push(&data)
                .map_err(|error| body_error(target, error))?;
        }
    }
    Ok((parts.status, capped.into_bytes()))
}
