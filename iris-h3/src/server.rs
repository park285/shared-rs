mod body;
mod endpoint;
mod handle;
mod options;
mod peers;
mod quic;
mod response;
#[cfg(test)]
mod tests;

use std::future::{Future, poll_fn};
use std::mem::DropGuard;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use bytes::Bytes;
use h3::error::StreamError;
use http::Method;
use http_body::Body;
use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

pub use self::body::RequestBody;
pub use self::handle::ServerHandle;
pub use self::options::ServerOptions;
use self::peers::{Admitted, HeadLimits, Peers};
pub use self::quic::ServerActivity;
use self::quic::{Deliveries, Pending};
use self::response::Responder;
use crate::certificate::{Certificates, Reload};
use crate::error::{Error, Kind};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(60);
const CLOSE_FLUSH_TIME: Duration = Duration::from_millis(100);
const MAX_FIELD_SECTION_SIZE: u64 = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RemoteAddr(pub SocketAddr);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drained {
    Complete,
    Forced { requests: usize, deliveries: usize },
}

#[derive(Clone, Copy, Debug)]
struct Timeouts {
    header_read: Duration,
    body_read: Option<Duration>,
    write: Option<Duration>,
    write_stall: Duration,
}

pub struct Server {
    endpoint: quinn::Endpoint,
    certificates: Arc<Certificates>,
    reload: Option<Reload>,
    timeouts: Timeouts,
    max_connections: NonZeroUsize,
    peers: Arc<Peers>,
    pending: Arc<Pending>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Server")
            .field("local", &self.endpoint.local_addr().ok())
            .field("reload", &self.reload)
            .field("timeouts", &self.timeouts)
            .field("max_connections", &self.max_connections)
            .finish_non_exhaustive()
    }
}

fn joined(result: Result<(), JoinError>, task: &str) {
    if let Err(error) = result
        && error.is_panic()
    {
        tracing::error!(task, "h3 server task panicked");
    }
}

impl Server {
    pub fn bind(options: &ServerOptions) -> Result<Self, Error> {
        let reload = options.validate()?;
        let certificates = Arc::new(Certificates::load(
            &options.cert_file,
            &options.key_file,
            options.key_file_access,
        )?);
        let endpoint = endpoint::bind(options, Arc::clone(&certificates))?;
        let peers = Peers::new(options.max_connections_per_peer, options.max_pending_heads);
        Ok(Self {
            endpoint,
            certificates,
            reload,
            timeouts: Timeouts {
                header_read: options.header_read_timeout,
                body_read: options.body_read_timeout,
                write: options.write_timeout,
                write_stall: WRITE_STALL_TIMEOUT,
            },
            max_connections: options.max_connections,
            peers: Arc::new(peers),
            pending: Arc::default(),
        })
    }

    pub fn handle(&self) -> ServerHandle {
        ServerHandle::new(Arc::clone(&self.certificates), Arc::clone(&self.pending))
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
        let reload = self.reload.map(|reload| {
            let certificates = Arc::clone(&self.certificates);
            DropGuard::new(tokio::spawn(certificates.run(reload)), |task| task.abort())
        });
        let (closing, closed) = watch::channel(());
        let serving = Serving {
            handler: Arc::new(handler),
            timeouts: self.timeouts,
            max_connections: self.max_connections,
            peers: Arc::clone(&self.peers),
            pending: Arc::clone(&self.pending),
        };
        let mut connections = JoinSet::new();
        tokio::pin!(shutdown);
        let deadline = loop {
            tokio::select! {
                biased;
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
        let drained = self.drain(&mut connections, deadline).await;
        self.endpoint.close(0_u32.into(), b"shutdown");
        while let Some(incoming) = self.endpoint.accept().await {
            incoming.refuse();
        }
        let flushed = deadline.max(Instant::now() + CLOSE_FLUSH_TIME);
        let _ = tokio::time::timeout_at(flushed, self.endpoint.wait_idle()).await;
        drained
    }

    async fn drain(&self, connections: &mut JoinSet<()>, deadline: Instant) -> Drained {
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
        let (requests, deliveries) = self.pending.counts();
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
    timeouts: Timeouts,
    max_connections: NonZeroUsize,
    peers: Arc<Peers>,
    pending: Arc<Pending>,
}

impl<F> Clone for Serving<F> {
    fn clone(&self) -> Self {
        Self {
            handler: Arc::clone(&self.handler),
            timeouts: self.timeouts,
            max_connections: self.max_connections,
            peers: Arc::clone(&self.peers),
            pending: Arc::clone(&self.pending),
        }
    }
}

type Resolver = h3::server::RequestResolver<quic::Connection, Bytes>;
type H3Connection = h3::server::Connection<quic::Connection, Bytes>;
type Resolved = (
    http::Request<()>,
    h3::server::RequestStream<quic::Bidi, Bytes>,
);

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
        let Some(admitted) = self.peers.admit(peer) else {
            incoming.refuse();
            return;
        };
        connections.spawn(self.clone().connection(incoming, admitted, closed.clone()));
    }

    async fn connection(
        self,
        incoming: quinn::Incoming,
        admitted: Admitted,
        mut closed: watch::Receiver<()>,
    ) {
        let _open = self.pending.connection();
        let deliveries = Deliveries::new(Arc::clone(&self.pending));
        let accepted = accept(
            incoming,
            &mut closed,
            deliveries.clone(),
            self.timeouts.write_stall,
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
                    self.start(&mut session, admitted.head_limits(), *resolver);
                }
                Next::Stopped => session.accepting = false,
                Next::Reaped => {}
            }
        }
    }

    fn start(&self, session: &mut Session, limits: HeadLimits, resolver: Resolver) {
        let counted = self.pending.request();
        let peer = session.peer.clone();
        session
            .requests
            .spawn(self.clone().request(resolver, limits, counted, peer));
    }

    async fn head(&self, resolver: Resolver, limits: HeadLimits) -> Option<Resolved> {
        let mut reading = pin!(resolver.resolve_request());
        let arrived = poll_fn(|context| Poll::Ready(reading.as_mut().poll(context))).await;
        let outcome = if let Poll::Ready(outcome) = arrived {
            outcome
        } else {
            let Some(_permit) = limits.acquire() else {
                self.pending.head_rejected();
                return None;
            };
            tokio::time::timeout(self.timeouts.header_read, reading)
                .await
                .ok()?
        };
        if let Err(StreamError::HeaderTooBig { .. }) = outcome {
            self.pending.head_rejected();
        }
        outcome.ok()
    }

    async fn request(
        self,
        resolver: Resolver,
        limits: HeadLimits,
        counted: quic::Held,
        peer: quinn::Connection,
    ) {
        let Some((head, stream)) = self.head(resolver, limits).await else {
            return;
        };
        let (sender, receiver) = stream.split();
        let head_only = head.method() == Method::HEAD;
        let body = RequestBody::new(receiver, self.timeouts.body_read);
        let mut request = head.map(|()| body);
        request
            .extensions_mut()
            .insert(remote_addr(peer.remote_address()));
        let response = (self.handler)(request).await;
        Responder::new(sender, peer, self.timeouts.write, Arc::clone(&self.pending))
            .send(head_only, response)
            .await;
        drop(counted);
    }
}

const fn remote_addr(address: SocketAddr) -> RemoteAddr {
    RemoteAddr(SocketAddr::new(address.ip().to_canonical(), address.port()))
}
