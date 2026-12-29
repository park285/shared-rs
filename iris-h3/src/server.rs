mod body;
mod peers;
mod quic;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::mem::DropGuard;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use h3::error::Code;
use http::header::CONTENT_LENGTH;
use http::{HeaderValue, Method, StatusCode};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use quinn::crypto::rustls::QuicServerConfig;
use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

pub use self::body::RequestBody;
use self::peers::{Admitted, Peers};
use self::quic::{Deliveries, Pending};
use crate::certificate::{Certificates, DEFAULT_RELOAD_INTERVAL};
use crate::connection::QuicSettings;
use crate::error::{Error, Kind};

const ALPN_H3: &[u8] = b"h3";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);
const PEER_SHARE: usize = 4;
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_FIELD_SECTION_SIZE: u64 = 64 << 10;

#[derive(Debug)]
#[non_exhaustive]
pub struct ServerOptions {
    pub address: SocketAddr,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
    pub reload_interval: Duration,
    pub header_read_timeout: Duration,
    pub body_read_timeout: Option<Duration>,
    pub max_connections: NonZeroUsize,
    pub max_connections_per_peer: NonZeroUsize,
}

impl ServerOptions {
    pub fn new(
        address: SocketAddr,
        cert_file: impl Into<PathBuf>,
        key_file: impl Into<PathBuf>,
        max_connections: NonZeroUsize,
    ) -> Self {
        Self {
            address,
            cert_file: cert_file.into(),
            key_file: key_file.into(),
            reload_interval: DEFAULT_RELOAD_INTERVAL,
            header_read_timeout: DEFAULT_HEADER_READ_TIMEOUT,
            body_read_timeout: Some(DEFAULT_BODY_READ_TIMEOUT),
            max_connections,
            max_connections_per_peer: NonZeroUsize::new(max_connections.get() / PEER_SHARE)
                .unwrap_or(NonZeroUsize::MIN),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RemoteAddr(pub SocketAddr);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drained {
    Complete,
    Forced { requests: usize, deliveries: usize },
}

pub struct Server {
    endpoint: quinn::Endpoint,
    certificates: Arc<Certificates>,
    first_reload: Instant,
    reload_interval: Duration,
    header_read_timeout: Duration,
    body_read_timeout: Option<Duration>,
    max_connections: NonZeroUsize,
    max_connections_per_peer: NonZeroUsize,
    write_stall_timeout: Duration,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Server")
            .field("local", &self.endpoint.local_addr().ok())
            .field("reload_interval", &self.reload_interval)
            .field("header_read_timeout", &self.header_read_timeout)
            .field("body_read_timeout", &self.body_read_timeout)
            .field("max_connections", &self.max_connections)
            .field("max_connections_per_peer", &self.max_connections_per_peer)
            .finish_non_exhaustive()
    }
}

fn config_error(
    context: &str,
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> Error {
    Error::caused(Kind::Config, context, error)
}

fn server_config(certificates: Arc<Certificates>) -> Result<quinn::ServerConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| config_error("h3 TLS versions", error))?
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    tls.alpn_protocols = vec![ALPN_H3.to_vec()];
    let quic =
        QuicServerConfig::try_from(tls).map_err(|error| config_error("h3 QUIC TLS", error))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic));
    let mut transport = QuicSettings {
        keep_alive: None,
        ..QuicSettings::STACK
    }
    .transport()?;
    transport.max_concurrent_bidi_streams(64_u32.into());
    config.transport_config(Arc::new(transport));
    Ok(config)
}

fn joined(result: Result<(), JoinError>, task: &str) {
    if let Err(error) = result
        && error.is_panic()
    {
        tracing::error!(task, "h3 server task panicked");
    }
}

fn validate(options: &ServerOptions) -> Result<Instant, Error> {
    let first_reload = Instant::now().checked_add(options.reload_interval);
    let refused = if options.reload_interval.is_zero() {
        "h3 certificate reload interval must be positive"
    } else if options.header_read_timeout.is_zero() {
        "h3 header read timeout must be positive"
    } else if options
        .body_read_timeout
        .is_some_and(|limit| limit.is_zero())
    {
        "h3 body read timeout must be positive; use None to disable it"
    } else if let Some(first_reload) = first_reload {
        return Ok(first_reload);
    } else {
        "h3 certificate reload interval is too large"
    };
    Err(Error::new(Kind::Config, refused))
}

impl Server {
    pub fn bind(options: &ServerOptions) -> Result<Self, Error> {
        let first_reload = validate(options)?;
        let certificates = Arc::new(Certificates::load(&options.cert_file, &options.key_file)?);
        let config = server_config(Arc::clone(&certificates))?;
        let endpoint = quinn::Endpoint::server(config, options.address)
            .map_err(|error| Error::caused(Kind::Failed, "bind h3 server", error))?;
        Ok(Self {
            endpoint,
            certificates,
            first_reload,
            reload_interval: options.reload_interval,
            header_read_timeout: options.header_read_timeout,
            body_read_timeout: options.body_read_timeout,
            max_connections: options.max_connections,
            max_connections_per_peer: options.max_connections_per_peer,
            write_stall_timeout: WRITE_STALL_TIMEOUT,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, Error> {
        self.endpoint
            .local_addr()
            .map_err(|error| Error::caused(Kind::Failed, "h3 server address", error))
    }

    pub async fn serve<F, R, B>(
        self,
        handler: F,
        shutdown: impl Future<Output = Instant>,
    ) -> Drained
    where
        F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
        R: Future<Output = http::Response<B>> + Send + 'static,
        B: Body<Data = Bytes> + Send + Unpin + 'static,
    {
        let certificates = Arc::clone(&self.certificates);
        let reload = DropGuard::new(
            tokio::spawn(certificates.run(self.first_reload, self.reload_interval)),
            |task| task.abort(),
        );
        let (closing, closed) = watch::channel(());
        let pending = Arc::new(Pending::default());
        let serving = Serving {
            handler: Arc::new(handler),
            header_read_timeout: self.header_read_timeout,
            body_read_timeout: self.body_read_timeout,
            max_connections: self.max_connections,
            max_connections_per_peer: self.max_connections_per_peer,
            peers: Arc::default(),
            write_stall_timeout: self.write_stall_timeout,
            pending: Arc::clone(&pending),
        };
        let mut connections = JoinSet::new();
        tokio::pin!(shutdown);
        let deadline = loop {
            tokio::select! {
                deadline = &mut shutdown => break deadline,
                incoming = self.endpoint.accept() => {
                    let Some(incoming) = incoming else { break Instant::now() };
                    serving.admit(incoming, &mut connections, &closed);
                }
                Some(result) = connections.join_next(), if !connections.is_empty() => {
                    joined(result, "connection");
                }
            }
        };
        drop(reload);
        closing.send_replace(());
        let drained = self.drain(&mut connections, &pending, deadline).await;
        self.endpoint.close(0_u32.into(), b"shutdown");
        let _ = tokio::time::timeout_at(deadline, self.endpoint.wait_idle()).await;
        drained
    }

    async fn drain(
        &self,
        connections: &mut JoinSet<()>,
        pending: &Pending,
        deadline: Instant,
    ) -> Drained {
        let finished = async {
            loop {
                tokio::select! {
                    result = connections.join_next() => match result {
                        Some(result) => joined(result, "connection"),
                        None => break,
                    },
                    Some(incoming) = self.endpoint.accept() => incoming.refuse(),
                }
            }
        };
        if tokio::time::timeout_at(deadline, finished).await.is_ok() {
            return Drained::Complete;
        }
        let (requests, deliveries) = pending.counts();
        connections.shutdown().await;
        tracing::warn!(
            requests,
            deliveries,
            "h3 drain deadline forced connections closed"
        );
        Drained::Forced {
            requests,
            deliveries,
        }
    }
}

struct Serving<F> {
    handler: Arc<F>,
    header_read_timeout: Duration,
    body_read_timeout: Option<Duration>,
    max_connections: NonZeroUsize,
    max_connections_per_peer: NonZeroUsize,
    peers: Arc<Peers>,
    write_stall_timeout: Duration,
    pending: Arc<Pending>,
}

impl<F> Clone for Serving<F> {
    fn clone(&self) -> Self {
        Self {
            handler: Arc::clone(&self.handler),
            header_read_timeout: self.header_read_timeout,
            body_read_timeout: self.body_read_timeout,
            max_connections: self.max_connections,
            max_connections_per_peer: self.max_connections_per_peer,
            peers: Arc::clone(&self.peers),
            write_stall_timeout: self.write_stall_timeout,
            pending: Arc::clone(&self.pending),
        }
    }
}

type Resolver = h3::server::RequestResolver<quic::Connection, Bytes>;
type H3Connection = h3::server::Connection<quic::Connection, Bytes>;
type ResponseSender = h3::server::RequestStream<quic::Sending, Bytes>;

async fn handshake(
    incoming: quinn::Incoming,
    deliveries: Deliveries,
    write_stall_timeout: Duration,
) -> Result<(H3Connection, quinn::Connection), Error> {
    let setup = async {
        let quic = incoming
            .await
            .map_err(|error| Error::caused(Kind::Failed, "h3 handshake", error))?;
        let peer = quic.clone();
        let mut builder = h3::server::builder();
        builder.max_field_section_size(MAX_FIELD_SECTION_SIZE);
        builder
            .build(quic::Connection::new(quic, deliveries, write_stall_timeout))
            .await
            .map(|connection| (connection, peer))
            .map_err(|error| Error::caused(Kind::Protocol, "h3 connection setup", error))
    };
    tokio::time::timeout(HANDSHAKE_TIMEOUT, setup)
        .await
        .map_err(|_| Error::new(Kind::TimedOut, "h3 handshake timed out"))?
}

async fn accept(
    incoming: quinn::Incoming,
    closed: &mut watch::Receiver<()>,
    deliveries: Deliveries,
    write_stall_timeout: Duration,
) -> Option<(H3Connection, quinn::Connection)> {
    let remote = incoming.remote_address();
    tokio::select! {
        _ = closed.changed() => None,
        connection = handshake(incoming, deliveries, write_stall_timeout) => match connection {
            Ok(connection) => Some(connection),
            Err(error) => {
                tracing::debug!(%remote, error = %error, "h3 handshake failed");
                None
            }
        },
    }
}

enum Next {
    Close,
    Request(Box<Resolver>),
    Stopped,
    Reaped,
}

struct Session {
    connection: H3Connection,
    peer: quinn::Connection,
    deliveries: Deliveries,
    requests: JoinSet<()>,
    delivering: JoinSet<()>,
    accepting: bool,
    closing: bool,
}

impl Session {
    fn settled(&mut self) -> bool {
        for delivery in self.deliveries.take() {
            self.delivering.spawn(delivery);
        }
        (self.closing || !self.accepting) && self.requests.is_empty() && self.delivering.is_empty()
    }

    async fn next(&mut self, closed: &mut watch::Receiver<()>) -> Next {
        tokio::select! {
            _ = closed.changed(), if !self.closing => Next::Close,
            accepted = self.connection.accept(), if self.accepting => match accepted {
                Ok(Some(resolver)) => Next::Request(Box::new(resolver)),
                _ => Next::Stopped,
            },
            Some(result) = self.requests.join_next(), if !self.requests.is_empty() => {
                joined(result, "request");
                Next::Reaped
            }
            Some(result) = self.delivering.join_next(), if !self.delivering.is_empty() => {
                joined(result, "delivery");
                Next::Reaped
            }
        }
    }
}

impl<F, R, B> Serving<F>
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<B>> + Send + 'static,
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    fn admit(
        &self,
        incoming: quinn::Incoming,
        connections: &mut JoinSet<()>,
        closed: &watch::Receiver<()>,
    ) {
        if !incoming.remote_address_validated() {
            if let Err(error) = incoming.retry() {
                error.into_incoming().refuse();
            }
            return;
        }
        while let Some(result) = connections.try_join_next() {
            joined(result, "connection");
        }
        if connections.len() >= self.max_connections.get() {
            incoming.refuse();
            return;
        }
        let peer = incoming.remote_address().ip();
        let Some(admitted) = self.peers.admit(peer, self.max_connections_per_peer) else {
            incoming.refuse();
            return;
        };
        connections.spawn(self.clone().connection(incoming, admitted, closed.clone()));
    }

    async fn connection(
        self,
        incoming: quinn::Incoming,
        _admitted: Admitted,
        mut closed: watch::Receiver<()>,
    ) {
        let deliveries = Deliveries::new(Arc::clone(&self.pending));
        let accepted = accept(
            incoming,
            &mut closed,
            deliveries.clone(),
            self.write_stall_timeout,
        );
        let Some((connection, peer)) = accepted.await else {
            return;
        };
        let mut session = Session {
            connection,
            peer,
            deliveries,
            requests: JoinSet::new(),
            delivering: JoinSet::new(),
            accepting: true,
            closing: false,
        };
        while !session.settled() {
            match session.next(&mut closed).await {
                Next::Close => {
                    session.closing = true;
                    let _ = session.connection.shutdown(0).await;
                }
                Next::Request(resolver) => {
                    let admitted = self.pending.request();
                    let remote = remote_addr(session.peer.remote_address());
                    session
                        .requests
                        .spawn(self.clone().request(*resolver, admitted, remote));
                }
                Next::Stopped => session.accepting = false,
                Next::Reaped => {}
            }
        }
    }

    async fn request(self, resolver: Resolver, admitted: quic::Held, remote: RemoteAddr) {
        let resolving = tokio::time::timeout(self.header_read_timeout, resolver.resolve_request());
        let Ok(Ok((head, stream))) = resolving.await else {
            return;
        };
        let (sender, receiver) = stream.split();
        let head_only = head.method() == Method::HEAD;
        let body = RequestBody::new(receiver, self.body_read_timeout);
        let mut request = head.map(|()| body);
        request.extensions_mut().insert(remote);
        let response = (self.handler)(request).await;
        respond(sender, head_only, response).await;
        drop(admitted);
    }
}

async fn next_response_frame<B>(body: &mut B) -> Option<Result<Frame<Bytes>, ()>>
where
    B: Body<Data = Bytes> + Unpin,
{
    BodyExt::frame(body)
        .await
        .map(|result| result.map_err(|_| ()))
}

async fn send_frame(sender: &mut ResponseSender, frame: Frame<Bytes>) -> bool {
    match frame.into_data() {
        Ok(chunk) => chunk.is_empty() || sender.send_data(chunk).await.is_ok(),
        Err(frame) => match frame.into_trailers() {
            Ok(trailers) => trailers.is_empty() || sender.send_trailers(trailers).await.is_ok(),
            Err(_) => true,
        },
    }
}

async fn stream_body<B>(sender: &mut ResponseSender, mut body: B) -> bool
where
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    while let Some(frame) = next_response_frame(&mut body).await {
        let Ok(frame) = frame else {
            sender.stop_stream(Code::H3_INTERNAL_ERROR);
            return false;
        };
        if !send_frame(sender, frame).await {
            return false;
        }
        tokio::task::consume_budget().await;
    }
    true
}

fn set_content_length<B: Body>(parts: &mut http::response::Parts, body: &B) {
    if !parts.headers.contains_key(CONTENT_LENGTH)
        && let Some(length) = body.size_hint().exact()
    {
        parts
            .headers
            .insert(CONTENT_LENGTH, HeaderValue::from(length));
    }
}

async fn respond<B>(mut sender: ResponseSender, head_only: bool, response: http::Response<B>)
where
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    let (mut parts, body) = response.into_parts();
    let has_body = carries_body(parts.status);
    if has_body {
        set_content_length(&mut parts, &body);
    }
    if sender
        .send_response(http::Response::from_parts(parts, ()))
        .await
        .is_err()
    {
        return;
    }
    if has_body && !head_only && !stream_body(&mut sender, body).await {
        return;
    }
    let _ = sender.finish().await;
}

const fn remote_addr(address: SocketAddr) -> RemoteAddr {
    RemoteAddr(SocketAddr::new(address.ip().to_canonical(), address.port()))
}

fn carries_body(status: StatusCode) -> bool {
    !(status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED)
}
