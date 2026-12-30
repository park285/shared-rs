mod streams;
#[cfg(test)]
mod tests;

use std::fmt;
use std::mem::DropGuard;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h3::error::{Code, StreamError};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use quinn::crypto::rustls::{HandshakeData, QuicClientConfig};
use rustls::client::Resumption;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use self::streams::{RequestSend, Requests};
use crate::error::{Error, Kind, Source};
use crate::roots::TrustAnchors;
#[cfg(feature = "x509")]
use crate::verifier::Verifier;

const ALPN_H3: &[u8] = b"h3";
pub const CLOSE_FLUSH: Duration = Duration::from_millis(100);
const MAX_RESPONSE_FIELD_SECTION_SIZE: u64 = 64 << 10;
const DEFAULT_SESSION_TICKETS: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuicSettings {
    pub initial_mtu: Option<u16>,
    pub max_udp_payload_size: Option<u16>,
    pub keep_alive: Option<Duration>,
    pub idle_timeout: Option<Duration>,
}

impl QuicSettings {
    pub const STACK: Self = Self {
        initial_mtu: Some(1200),
        max_udp_payload_size: None,
        keep_alive: Some(Duration::from_secs(10)),
        idle_timeout: Some(Duration::from_secs(60)),
    };

    pub(crate) fn transport(self) -> Result<quinn::TransportConfig, Error> {
        let mut transport = quinn::TransportConfig::default();
        if let Some(mtu) = self.initial_mtu {
            transport.initial_mtu(mtu);
        }
        if let Some(period) = self.keep_alive {
            transport.keep_alive_interval(Some(period));
        }
        if let Some(idle) = self.idle_timeout {
            let idle = quinn::IdleTimeout::try_from(idle).map_err(config_error)?;
            transport.max_idle_timeout(Some(idle));
        }
        Ok(transport)
    }

    pub(crate) fn endpoint(self) -> Result<quinn::EndpointConfig, Error> {
        let mut endpoint = quinn::EndpointConfig::default();
        if let Some(size) = self.max_udp_payload_size {
            endpoint.max_udp_payload_size(size).map_err(config_error)?;
        }
        Ok(endpoint)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientSettings {
    pub quic: QuicSettings,
    pub session_tickets: usize,
}

impl From<QuicSettings> for ClientSettings {
    fn from(quic: QuicSettings) -> Self {
        Self {
            quic,
            session_tickets: DEFAULT_SESSION_TICKETS,
        }
    }
}

#[derive(Clone)]
pub struct ClientConfig {
    quic: quinn::ClientConfig,
    endpoint: quinn::EndpointConfig,
}

impl ClientConfig {
    pub(crate) fn resizes_udp_payloads(&self) -> bool {
        self.endpoint.get_max_udp_payload_size()
            != quinn::EndpointConfig::default().get_max_udp_payload_size()
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .finish_non_exhaustive()
    }
}

fn config_error(error: impl Into<Source>) -> Error {
    Error::wrapped(Kind::Config, error)
}

fn failed(error: impl Into<Source>) -> Error {
    Error::wrapped(Kind::Failed, error)
}

pub fn client_config(
    anchors: &TrustAnchors,
    settings: impl Into<ClientSettings>,
) -> Result<ClientConfig, Error> {
    let ClientSettings {
        quic: settings,
        session_tickets,
    } = settings.into();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(config_error)?;
    let mut crypto = match anchors {
        TrustAnchors::WebPki(roots) => builder
            .with_root_certificates(Arc::clone(roots))
            .with_no_client_auth(),
        #[cfg(feature = "x509")]
        TrustAnchors::PinnedLeaves { roots, leaves } => {
            let verifier =
                Verifier::new(Arc::clone(roots), leaves.clone(), provider).map_err(config_error)?;
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        }
        #[cfg(not(feature = "x509"))]
        TrustAnchors::PinnedLeaves { .. } => {
            return Err(Error::new(
                Kind::Config,
                "pinned h3 certificates need the x509 feature",
            ));
        }
    };
    crypto.alpn_protocols = vec![ALPN_H3.to_vec()];
    crypto.resumption = Resumption::in_memory_sessions(session_tickets);
    let quic = QuicClientConfig::try_from(crypto).map_err(config_error)?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic));
    config.transport_config(Arc::new(settings.transport()?));
    Ok(ClientConfig {
        quic: config,
        endpoint: settings.endpoint()?,
    })
}

type Driver = DropGuard<JoinHandle<()>, fn(JoinHandle<()>)>;
type ClientSendStream = h3::client::RequestStream<RequestSend, Bytes>;
type ClientRecvStream = h3::client::RequestStream<h3_quinn::RecvStream, Bytes>;

pub struct Connection {
    sender: h3::client::SendRequest<Requests<h3_quinn::OpenStreams>, Bytes>,
    quic: quinn::Connection,
    _driver: Driver,
    endpoint: quinn::Endpoint,
    ended: Arc<AtomicBool>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Connection")
            .field("remote", &self.quic.remote_address())
            .finish_non_exhaustive()
    }
}

fn connection_error(error: quinn::ConnectionError) -> Error {
    let kind = if matches!(error, quinn::ConnectionError::TimedOut) {
        Kind::TimedOut
    } else {
        Kind::Failed
    };
    Error::wrapped(kind, error)
}

fn open_stream_error(error: StreamError) -> Error {
    let unprocessed = match &error {
        StreamError::RemoteClosing { .. } => true,
        StreamError::RemoteTerminate { code, .. } => *code == Code::H3_REQUEST_REJECTED,
        _ => false,
    };
    let kind = if unprocessed {
        Kind::Unprocessed
    } else {
        Kind::Failed
    };
    Error::wrapped(kind, error)
}

fn after_open_stream_error(error: StreamError) -> Error {
    let kind = if matches!(
        &error,
        StreamError::RemoteTerminate { code, .. } if *code == Code::H3_REQUEST_REJECTED
    ) {
        Kind::Unprocessed
    } else {
        Kind::Failed
    };
    Error::wrapped(kind, error)
}

fn negotiated_h3(quic: &quinn::Connection) -> Result<(), Error> {
    let protocol = quic
        .handshake_data()
        .and_then(|data| data.downcast::<HandshakeData>().ok())
        .and_then(|data| data.protocol);
    if protocol.as_deref() == Some(ALPN_H3) {
        return Ok(());
    }
    Err(Error::new(Kind::Protocol, "h3 ALPN was not negotiated"))
}

pub fn client_endpoint(
    config: &ClientConfig,
    address: SocketAddr,
) -> Result<quinn::Endpoint, Error> {
    let bind = if address.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let socket = UdpSocket::bind(bind).map_err(failed)?;
    quinn::Endpoint::new(
        config.endpoint.clone(),
        None,
        socket,
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(failed)
}

pub fn handshake_deadline(limit: Option<Duration>) -> Option<Instant> {
    limit.and_then(|limit| Instant::now().checked_add(limit))
}

pub async fn within<T>(
    deadline: Option<Instant>,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, work)
            .await
            .map_err(|_| Error::new(Kind::TimedOut, "timeout: no recent network activity"))?,
        None => work.await,
    }
}

pub fn start(
    endpoint: &quinn::Endpoint,
    config: &ClientConfig,
    address: SocketAddr,
    server_name: &str,
) -> Result<quinn::Connecting, quinn::ConnectError> {
    endpoint.connect_with(config.quic.clone(), address, server_name)
}

pub async fn establish(
    endpoint: quinn::Endpoint,
    connecting: quinn::Connecting,
) -> Result<Connection, Error> {
    let quic = connecting.await.map_err(connection_error)?;
    negotiated_h3(&quic)?;
    let (mut driver, sender) = h3::client::builder()
        .max_field_section_size(MAX_RESPONSE_FIELD_SECTION_SIZE)
        .build(Requests::new(quic.clone()))
        .await
        .map_err(failed)?;
    let ended = Arc::new(AtomicBool::new(false));
    let task = tokio::spawn({
        let ended = Arc::clone(&ended);
        async move {
            let _ended = DropGuard::new(ended, |ended| ended.store(true, Ordering::Release));
            let _ = std::future::poll_fn(|context| driver.poll_close(context)).await;
        }
    });
    Ok(Connection {
        sender,
        quic,
        _driver: DropGuard::new(task, |handle| handle.abort()),
        endpoint,
        ended,
    })
}

#[derive(Debug)]
pub struct Response {
    pub head: http::response::Parts,
    pub body: RecvBody,
}

enum RecvStage {
    Data,
    Trailers,
    Done,
}

type UploadHandle = JoinHandle<Result<(), Error>>;

type PendingUpload = DropGuard<UploadHandle, fn(UploadHandle)>;

pub struct RecvBody {
    stream: ClientRecvStream,
    stage: RecvStage,
    _upload: Option<PendingUpload>,
    _connection: Arc<Connection>,
}

impl fmt::Debug for RecvBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RecvBody").finish_non_exhaustive()
    }
}

impl RecvBody {
    const fn new(
        stream: ClientRecvStream,
        upload: Option<PendingUpload>,
        connection: Arc<Connection>,
    ) -> Self {
        Self {
            stream,
            stage: RecvStage::Data,
            _upload: upload,
            _connection: connection,
        }
    }

    pub async fn next(&mut self) -> Result<Option<Bytes>, Error> {
        while let Some(frame) = self.frame().await {
            if let Ok(data) = frame?.into_data() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}

impl Body for RecvBody {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        let this = self.get_mut();
        let trailers = loop {
            match this.stage {
                RecvStage::Data => match ready!(this.stream.poll_recv_data(context)) {
                    Ok(Some(mut data)) => {
                        let chunk = data.copy_to_bytes(data.remaining());
                        return Poll::Ready(Some(Ok(Frame::data(chunk))));
                    }
                    Ok(None) => this.stage = RecvStage::Trailers,
                    Err(error) => break Err(error),
                },
                RecvStage::Trailers => break ready!(this.stream.poll_recv_trailers(context)),
                RecvStage::Done => return Poll::Ready(None),
            }
        };
        this.stage = RecvStage::Done;
        Poll::Ready(match trailers {
            Ok(headers) => headers.map(|headers| Ok(Frame::trailers(headers))),
            Err(error) => Some(Err(after_open_stream_error(error))),
        })
    }
}

pub enum SendOutcome<B> {
    Unprocessed { error: Error, body: Option<B> },
    Failed(Error),
}

impl<B> SendOutcome<B> {
    pub(crate) fn into_error(self) -> Error {
        match self {
            Self::Unprocessed { error, .. } | Self::Failed(error) => error,
        }
    }

    fn from_error(error: Error, body: Option<B>) -> Self {
        if error.kind() == Kind::Unprocessed {
            Self::Unprocessed { error, body }
        } else {
            Self::Failed(error)
        }
    }
}

async fn send_request_frame(
    send_stream: &mut ClientSendStream,
    frame: Frame<Bytes>,
) -> Result<(), StreamError> {
    match frame.into_data() {
        Ok(chunk) if !chunk.is_empty() => send_stream.send_data(chunk).await,
        Ok(_) => Ok(()),
        Err(frame) => match frame.into_trailers() {
            Ok(trailers) if !trailers.is_empty() => send_stream.send_trailers(trailers).await,
            _ => Ok(()),
        },
    }
}

async fn next_request_frame<B>(body: &mut Pin<&mut B>) -> Option<Result<Frame<Bytes>, Error>>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Source>,
{
    BodyExt::frame(body)
        .await
        .map(|result| result.map_err(|error| Error::request_body("read h3 request body", error)))
}

async fn finish_upload(mut upload: ClientSendStream) -> Result<(), Error> {
    match upload.finish().await {
        Ok(()) | Err(StreamError::RemoteTerminate { .. }) => Ok(()),
        Err(error) => Err(after_open_stream_error(error)),
    }
}

async fn upload_body<B>(mut upload: ClientSendStream, body: B) -> Result<(), Error>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Source>,
{
    let mut body = std::pin::pin!(body);
    while let Some(frame) = next_request_frame(&mut body).await {
        if let Err(error) = send_request_frame(&mut upload, frame?).await {
            return match error {
                StreamError::RemoteTerminate { .. } => Ok(()),
                other => Err(after_open_stream_error(other)),
            };
        }
        tokio::task::consume_budget().await;
    }
    finish_upload(upload).await
}

async fn recv_response_head(
    recv_stream: &mut ClientRecvStream,
) -> Result<http::response::Parts, Error> {
    loop {
        let response = recv_stream
            .recv_response()
            .await
            .map_err(after_open_stream_error)?;
        if !response.status().is_informational() {
            return Ok(response.into_parts().0);
        }
    }
}

enum First {
    Uploaded(Result<(), Error>),
    Answered(Result<http::response::Parts, Error>),
}

async fn drive_exchange<B>(
    connection: Arc<Connection>,
    upload: ClientSendStream,
    mut recv_stream: ClientRecvStream,
    body: B,
) -> Result<Response, Error>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Source>,
{
    let mut upload = Box::pin(upload_body(upload, body));
    let (head, upload) = {
        let mut response = std::pin::pin!(recv_response_head(&mut recv_stream));
        let first = std::future::poll_fn(|context| {
            if let Poll::Ready(uploaded) = upload.as_mut().poll(context) {
                return Poll::Ready(First::Uploaded(uploaded));
            }
            response.as_mut().poll(context).map(First::Answered)
        });
        match first.await {
            First::Uploaded(uploaded) => {
                uploaded?;
                (response.await?, None)
            }
            First::Answered(received) => {
                let head = received?;
                let pending: PendingUpload =
                    DropGuard::new(tokio::spawn(upload), |task| task.abort());
                (head, Some(pending))
            }
        }
    };
    Ok(Response::new(head, recv_stream, upload, connection))
}

impl Connection {
    pub fn close(&self) {
        self.quic.close(0_u32.into(), b"");
    }

    pub async fn close_flushed(&self) {
        self.close();
        let _ = tokio::time::timeout(CLOSE_FLUSH, self.endpoint.wait_idle()).await;
    }

    pub fn is_closed(&self) -> bool {
        self.quic.close_reason().is_some() || self.ended.load(Ordering::Acquire)
    }

    pub fn timed_out(&self) -> bool {
        matches!(
            self.quic.close_reason(),
            Some(quinn::ConnectionError::TimedOut)
        )
    }

    pub async fn send<B>(self: Arc<Self>, request: http::Request<B>) -> Result<Response, Error>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Source>,
    {
        let (parts, body) = request.into_parts();
        let head = http::Request::from_parts(parts, ());
        self.open(head).await?.send(body).await
    }

    pub async fn open(self: Arc<Self>, head: http::Request<()>) -> Result<OpenRequest, Error> {
        let mut sender = self.sender.clone();
        let stream = sender.send_request(head).await.map_err(open_stream_error)?;
        let (upload, recv) = stream.split();
        Ok(OpenRequest {
            upload,
            recv,
            connection: self,
        })
    }

    pub(crate) async fn send_retryable<B>(
        self: Arc<Self>,
        request: http::Request<()>,
        body: B,
    ) -> Result<Response, SendOutcome<B>>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Source>,
    {
        let open = match self.open(request).await {
            Ok(open) => open,
            Err(error) => return Err(SendOutcome::from_error(error, Some(body))),
        };
        if body.is_end_stream() {
            return open
                .send_empty()
                .await
                .map_err(|error| SendOutcome::from_error(error, Some(body)));
        }
        open.send(body).await.map_err(SendOutcome::Failed)
    }
}

pub struct OpenRequest {
    upload: ClientSendStream,
    recv: ClientRecvStream,
    connection: Arc<Connection>,
}

impl fmt::Debug for OpenRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenRequest")
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

impl OpenRequest {
    pub async fn send<B>(self, body: B) -> Result<Response, Error>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Source>,
    {
        if body.is_end_stream() {
            return self.send_empty().await;
        }
        drive_exchange(self.connection, self.upload, self.recv, body).await
    }

    async fn send_empty(mut self) -> Result<Response, Error> {
        finish_upload(self.upload).await?;
        let head = recv_response_head(&mut self.recv).await?;
        Ok(Response::new(head, self.recv, None, self.connection))
    }
}

impl Response {
    const fn new(
        head: http::response::Parts,
        stream: ClientRecvStream,
        upload: Option<PendingUpload>,
        connection: Arc<Connection>,
    ) -> Self {
        Self {
            head,
            body: RecvBody::new(stream, upload, connection),
        }
    }
}
