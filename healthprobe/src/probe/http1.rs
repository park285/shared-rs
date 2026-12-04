use std::mem::DropGuard;

use bytes::Bytes;
use http::header::HOST;
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::Empty;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::{API_KEY, BODY_LIMIT, Cause, Error, Target, read_error, request_error};

fn request(target: &Target<'_>, key: Option<&HeaderValue>) -> Result<Request<Empty<Bytes>>, Error> {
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
    builder.body(Empty::new()).map_err(Error::Build)
}

pub async fn get(
    target: &Target<'_>,
    key: Option<&HeaderValue>,
) -> Result<(StatusCode, Bytes), Error> {
    let message = request(target, key)?;
    let failed = |error| request_error(target, Cause::Http1(error));
    let stream = TcpStream::connect((target.host.as_str(), target.port))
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
    let bytes = httputil::read_limited(body, BODY_LIMIT)
        .await
        .map_err(|error| read_error(target, error, Cause::Http1))?;
    Ok((parts.status, bytes))
}
