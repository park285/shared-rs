use std::mem::DropGuard;

use bytes::Bytes;
use http::header::HOST;
use http::uri::Authority;
use http::{HeaderValue, Method, Request};
use http_body_util::Empty;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::{
    error::{Cause, Error},
    exchange::{API_KEY, BODY_LIMIT, read_error, request_error, succeeded},
    target::TargetUrl,
};

fn request(target: &TargetUrl, key: Option<&HeaderValue>) -> Result<Request<Empty<Bytes>>, Error> {
    let path = target.path_and_query();
    let host = target.uri().authority().map_or("", Authority::as_str);
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(HOST, host);
    if let Some(key) = key {
        builder = builder.header(API_KEY, key.clone());
    }
    builder.body(Empty::new()).map_err(Error::Build)
}

pub async fn get(target: &TargetUrl, key: Option<&HeaderValue>) -> Result<Bytes, Error> {
    let message = request(target, key)?;
    let failed = |error| request_error(target, Cause::Http1(error));
    let stream = TcpStream::connect((target.host(), target.port_u16()))
        .await
        .map_err(|error| request_error(target, Cause::Connect(error)))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(failed)?;
    let _driver = DropGuard::new(
        tokio::spawn(async move {
            let _ = connection.await;
        }),
        |task| task.abort(),
    );
    let response = sender.send_request(message).await.map_err(failed)?;
    let (parts, body) = response.into_parts();
    succeeded(target, parts.status)?;
    httputil::read_limited(body, BODY_LIMIT)
        .await
        .map_err(|error| read_error(target, error, Cause::Http1))
}
