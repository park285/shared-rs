mod body;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::mem::DropGuard;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::CONTENT_LENGTH;
use http::{HeaderValue, Method, StatusCode};
use quinn::crypto::rustls::QuicServerConfig;
use tokio::sync::watch;
use tokio::task::JoinSet;

pub use self::body::RequestBody;
use crate::certificate::Certificates;
use crate::connection::QuicSettings;
use crate::error::{Error, Kind};

const ALPN_H3: &[u8] = b"h3";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FIELD_SECTION_SIZE: u64 = 1 << 20;
const IDLE_LINGER: Duration = Duration::from_secs(1);

pub struct ServerOptions {
    pub address: SocketAddr,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
    pub reload_interval: Duration,
    pub body_read_timeout: Option<Duration>,
    pub drain_timeout: Duration,
}

pub struct Server {
    endpoint: quinn::Endpoint,
    certificates: Arc<Certificates>,
    reload_interval: Duration,
    body_read_timeout: Option<Duration>,
    drain_timeout: Duration,
}

fn config_error(error: impl std::fmt::Display) -> Error {
    Error::new(Kind::Config, error)
}

fn server_config(certificates: Arc<Certificates>) -> Result<quinn::ServerConfig, Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(config_error)?
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    tls.alpn_protocols = vec![ALPN_H3.to_vec()];
    let quic = QuicServerConfig::try_from(tls).map_err(config_error)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic));
    config.transport_config(Arc::new(QuicSettings::STACK.transport()?));
    Ok(config)
}

impl Server {
    pub fn bind(options: &ServerOptions) -> Result<Self, Error> {
        if options.reload_interval.is_zero() {
            return Err(config_error(
                "h3 certificate reload interval must be positive",
            ));
        }
        if options
            .body_read_timeout
            .is_some_and(|limit| limit.is_zero())
        {
            return Err(config_error(
                "h3 body read timeout must be positive; use None to disable it",
            ));
        }
        let certificates = Arc::new(Certificates::load(&options.cert_file, &options.key_file)?);
        let config = server_config(Arc::clone(&certificates))?;
        let endpoint = quinn::Endpoint::server(config, options.address)
            .map_err(|error| Error::new(Kind::Failed, format!("bind h3 server: {error}")))?;
        Ok(Self {
            endpoint,
            certificates,
            reload_interval: options.reload_interval,
            body_read_timeout: options.body_read_timeout,
            drain_timeout: options.drain_timeout,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, Error> {
        self.endpoint
            .local_addr()
            .map_err(|error| Error::new(Kind::Failed, error))
    }

    pub async fn serve<F, R>(self, handler: F, shutdown: impl Future<Output = ()>)
    where
        F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
        R: Future<Output = http::Response<Bytes>> + Send + 'static,
    {
        let certificates = Arc::clone(&self.certificates);
        let interval = self.reload_interval;
        let reload = DropGuard::new(
            tokio::spawn(async move { certificates.run(interval).await }),
            |task| task.abort(),
        );
        let (closing, closed) = watch::channel(());
        let mut connections = JoinSet::new();
        let handler = Arc::new(handler);
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                incoming = self.endpoint.accept() => {
                    let Some(incoming) = incoming else { break };
                    let serving = Serving {
                        handler: Arc::clone(&handler),
                        body_read_timeout: self.body_read_timeout,
                    };
                    connections.spawn(serving.connection(incoming, closed.clone()));
                }
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
            }
        }
        drop(reload);
        self.drain(connections, &closing).await;
    }

    async fn drain(&self, mut connections: JoinSet<()>, closing: &watch::Sender<()>) {
        self.endpoint.set_server_config(None);
        closing.send_replace(());
        let drained = async { while connections.join_next().await.is_some() {} };
        if tokio::time::timeout(self.drain_timeout, drained)
            .await
            .is_err()
        {
            connections.abort_all();
        }
        self.endpoint.close(0_u32.into(), b"shutdown");
        let _ = tokio::time::timeout(self.drain_timeout, self.endpoint.wait_idle()).await;
    }
}

struct Serving<F> {
    handler: Arc<F>,
    body_read_timeout: Option<Duration>,
}

impl<F> Clone for Serving<F> {
    fn clone(&self) -> Self {
        Self {
            handler: Arc::clone(&self.handler),
            body_read_timeout: self.body_read_timeout,
        }
    }
}

type Resolver = h3::server::RequestResolver<h3_quinn::Connection, Bytes>;
type H3Connection = h3::server::Connection<h3_quinn::Connection, Bytes>;

enum Next {
    Close,
    Request(Box<Resolver>),
    Reaped,
    End,
}

async fn next(
    connection: &mut H3Connection,
    closed: &mut watch::Receiver<()>,
    requests: &mut JoinSet<()>,
    closing: bool,
) -> Next {
    let idle = closing && requests.is_empty();
    tokio::select! {
        _ = closed.changed(), if !closing => Next::Close,
        () = tokio::time::sleep(IDLE_LINGER), if idle => Next::End,
        accepted = connection.accept() => match accepted {
            Ok(Some(resolver)) => Next::Request(Box::new(resolver)),
            _ => Next::End,
        },
        Some(_) = requests.join_next(), if !requests.is_empty() => Next::Reaped,
    }
}

async fn accept(incoming: quinn::Incoming) -> Option<H3Connection> {
    let quic = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming)
        .await
        .ok()?
        .ok()?;
    let mut builder = h3::server::builder();
    builder.max_field_section_size(MAX_FIELD_SECTION_SIZE);
    builder.build(h3_quinn::Connection::new(quic)).await.ok()
}

impl<F, R> Serving<F>
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<Bytes>> + Send + 'static,
{
    async fn connection(self, incoming: quinn::Incoming, mut closed: watch::Receiver<()>) {
        let Some(mut connection) = accept(incoming).await else {
            return;
        };
        let mut requests = JoinSet::new();
        let mut closing = false;
        loop {
            match next(&mut connection, &mut closed, &mut requests, closing).await {
                Next::Close => {
                    closing = true;
                    let _ = connection.shutdown(0).await;
                }
                Next::Request(resolver) => {
                    requests.spawn(self.clone().request(*resolver));
                }
                Next::Reaped => {}
                Next::End => break,
            }
        }
        while requests.join_next().await.is_some() {}
    }

    async fn request(self, resolver: Resolver) {
        let Ok((head, stream)) = resolver.resolve_request().await else {
            return;
        };
        let (mut sender, receiver) = stream.split();
        let head_only = head.method() == Method::HEAD;
        let body = RequestBody::new(receiver, self.body_read_timeout);
        let response = (self.handler)(head.map(|()| body)).await;
        let (parts, payload) = framed(response, head_only);
        if sender
            .send_response(http::Response::from_parts(parts, ()))
            .await
            .is_err()
        {
            return;
        }
        if !payload.is_empty() && sender.send_data(payload).await.is_err() {
            return;
        }
        let _ = sender.finish().await;
    }
}

fn framed(response: http::Response<Bytes>, head_only: bool) -> (http::response::Parts, Bytes) {
    let (mut parts, payload) = response.into_parts();
    if !carries_body(parts.status) {
        return (parts, Bytes::new());
    }
    parts
        .headers
        .entry(CONTENT_LENGTH)
        .or_insert_with(|| HeaderValue::from(payload.len()));
    if head_only {
        return (parts, Bytes::new());
    }
    (parts, payload)
}

fn carries_body(status: StatusCode) -> bool {
    !(status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED)
}
