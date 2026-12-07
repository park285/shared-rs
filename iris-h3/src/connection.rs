use std::fmt;
use std::mem::DropGuard;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h3::error::{Code, StreamError};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use quinn::crypto::rustls::{HandshakeData, QuicClientConfig};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::{Error, Kind, Source};
use crate::roots::TrustAnchors;
use crate::verifier::Verifier;

const ALPN_H3: &[u8] = b"h3";
pub const CLOSE_FLUSH: Duration = Duration::from_millis(100);
const MAX_RESPONSE_FIELD_SECTION_SIZE: u64 = 64 << 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuicSettings {
    pub initial_mtu: Option<u16>,
    pub keep_alive: Option<Duration>,
    pub idle_timeout: Option<Duration>,
}

impl QuicSettings {
    pub const STACK: Self = Self {
        initial_mtu: Some(1200),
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
}

#[derive(Clone)]
pub struct ClientConfig(quinn::ClientConfig);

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
    settings: QuicSettings,
) -> Result<ClientConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(config_error)?;
    let mut crypto = match anchors {
        TrustAnchors::WebPki(roots) => builder
            .with_root_certificates(Arc::clone(roots))
            .with_no_client_auth(),
        TrustAnchors::PinnedLeaves { roots, leaves } => {
            let verifier =
                Verifier::new(Arc::clone(roots), leaves.clone(), provider).map_err(config_error)?;
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        }
    };
    crypto.alpn_protocols = vec![ALPN_H3.to_vec()];
    let quic = QuicClientConfig::try_from(crypto).map_err(config_error)?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic));
    config.transport_config(Arc::new(settings.transport()?));
    Ok(ClientConfig(config))
}

type Driver = DropGuard<JoinHandle<()>, fn(JoinHandle<()>)>;
type ClientSendStream = h3::client::RequestStream<h3_quinn::SendStream<Bytes>, Bytes>;
type ClientRecvStream = h3::client::RequestStream<h3_quinn::RecvStream, Bytes>;

pub struct Connection {
    sender: h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>,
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

fn connection_error(error: &quinn::ConnectionError) -> Error {
    let kind = if matches!(error, quinn::ConnectionError::TimedOut) {
        Kind::TimedOut
    } else {
        Kind::Failed
    };
    Error::wrapped(kind, error.clone())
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

pub fn client_endpoint(address: SocketAddr) -> Result<quinn::Endpoint, Error> {
    let bind = if address.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    quinn::Endpoint::client(bind).map_err(failed)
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
    endpoint.connect_with(config.0.clone(), address, server_name)
}

pub async fn establish(
    endpoint: quinn::Endpoint,
    connecting: quinn::Connecting,
    deadline: Option<Instant>,
) -> Result<Connection, Error> {
    let (quic, mut driver, sender) = within(deadline, async {
        let quic = connecting.await.map_err(|error| connection_error(&error))?;
        negotiated_h3(&quic)?;
        let (driver, sender) = h3::client::builder()
            .max_field_section_size(MAX_RESPONSE_FIELD_SECTION_SIZE)
            .build(h3_quinn::Connection::new(quic.clone()))
            .await
            .map_err(failed)?;
        Ok((quic, driver, sender))
    })
    .await?;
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
type FramePoll = Poll<Option<Result<Frame<Bytes>, Error>>>;

struct AbortOnDrop(Option<UploadHandle>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

pub struct RecvBody {
    stream: ClientRecvStream,
    stage: RecvStage,
    _upload: Option<AbortOnDrop>,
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
        upload: Option<AbortOnDrop>,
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
        loop {
            let Some(frame) =
                std::future::poll_fn(|context| Pin::new(&mut *self).poll_frame(context)).await
            else {
                return Ok(None);
            };
            if let Ok(data) = frame?.into_data() {
                return Ok(Some(data));
            }
        }
    }

    fn poll_data_stage(&mut self, context: &mut Context<'_>) -> FramePoll {
        match self.stream.poll_recv_data(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(Some(mut data))) => {
                Poll::Ready(Some(Ok(Frame::data(data.copy_to_bytes(data.remaining())))))
            }
            Poll::Ready(Ok(None)) => {
                self.stage = RecvStage::Trailers;
                self.poll_trailers_stage(context)
            }
            Poll::Ready(Err(error)) => {
                self.stage = RecvStage::Done;
                Poll::Ready(Some(Err(after_open_stream_error(error))))
            }
        }
    }

    fn poll_trailers_stage(&mut self, context: &mut Context<'_>) -> FramePoll {
        match self.stream.poll_recv_trailers(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(Some(trailers))) => {
                self.stage = RecvStage::Done;
                Poll::Ready(Some(Ok(Frame::trailers(trailers))))
            }
            Poll::Ready(Ok(None)) => {
                self.stage = RecvStage::Done;
                Poll::Ready(None)
            }
            Poll::Ready(Err(error)) => {
                self.stage = RecvStage::Done;
                Poll::Ready(Some(Err(after_open_stream_error(error))))
            }
        }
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
        match this.stage {
            RecvStage::Data => this.poll_data_stage(context),
            RecvStage::Trailers => this.poll_trailers_stage(context),
            RecvStage::Done => Poll::Ready(None),
        }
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
    BodyExt::frame(body).await.map(|result| {
        result.map_err(|error| Error::caused(Kind::Failed, "read h3 request body", error))
    })
}

async fn upload_body<B>(mut send_stream: ClientSendStream, body: B) -> Result<(), Error>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Source>,
{
    let mut body = std::pin::pin!(body);
    while let Some(frame) = next_request_frame(&mut body).await {
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                send_stream.stop_stream(Code::H3_REQUEST_CANCELLED);
                return Err(error);
            }
        };
        if let Err(error) = send_request_frame(&mut send_stream, frame).await {
            return match error {
                StreamError::RemoteTerminate { .. } => Ok(()),
                other => Err(after_open_stream_error(other)),
            };
        }
    }
    match send_stream.finish().await {
        Ok(()) | Err(StreamError::RemoteTerminate { .. }) => Ok(()),
        Err(error) => Err(after_open_stream_error(error)),
    }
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

async fn join_upload(upload: &mut AbortOnDrop) -> Result<(), Error> {
    let Some(handle) = upload.0.as_mut() else {
        return Ok(());
    };
    let result = handle.await;
    upload.0 = None;
    match result {
        Ok(outcome) => outcome,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(Error::new(Kind::Failed, "h3 request upload cancelled")),
    }
}

struct ExchangedHead {
    head: http::response::Parts,
    recv_stream: ClientRecvStream,
    upload: Option<AbortOnDrop>,
}

async fn drive_exchange<B>(
    send_stream: ClientSendStream,
    mut recv_stream: ClientRecvStream,
    body: B,
) -> Result<ExchangedHead, Error>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Source>,
{
    let mut upload = AbortOnDrop(Some(tokio::spawn(upload_body(send_stream, body))));
    let mut upload_done = false;
    loop {
        tokio::select! {
            head = recv_response_head(&mut recv_stream) => {
                let head = head?;
                let pending = (!upload_done).then(|| AbortOnDrop(upload.0.take()));
                return Ok(ExchangedHead {
                    head,
                    recv_stream,
                    upload: pending,
                });
            }
            joined = join_upload(&mut upload), if !upload_done => {
                joined?;
                upload_done = true;
            }
        }
    }
}

impl Connection {
    pub fn close(&self) {
        self.quic.close(0_u32.into(), b"");
    }

    pub(crate) async fn close_flushed(&self) {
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
        self.send_retryable(head, body)
            .await
            .map_err(SendOutcome::into_error)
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
        let mut sender = self.sender.clone();
        let stream = match sender.send_request(request).await {
            Ok(stream) => stream,
            Err(error) => {
                return Err(SendOutcome::from_error(
                    open_stream_error(error),
                    Some(body),
                ));
            }
        };
        let (mut send_stream, mut recv_stream) = stream.split();
        if body.is_end_stream() {
            if let Err(error) = send_stream.finish().await
                && !matches!(error, StreamError::RemoteTerminate { .. })
            {
                return Err(SendOutcome::from_error(
                    after_open_stream_error(error),
                    Some(body),
                ));
            }
            let head = recv_response_head(&mut recv_stream)
                .await
                .map_err(|error| SendOutcome::from_error(error, Some(body)))?;
            return Ok(Response::new(head, recv_stream, None, self));
        }
        let exchanged = drive_exchange(send_stream, recv_stream, body)
            .await
            .map_err(SendOutcome::Failed)?;
        Ok(Response::new(
            exchanged.head,
            exchanged.recv_stream,
            exchanged.upload,
            self,
        ))
    }
}

impl Response {
    const fn new(
        head: http::response::Parts,
        stream: ClientRecvStream,
        upload: Option<AbortOnDrop>,
        connection: Arc<Connection>,
    ) -> Self {
        Self {
            head,
            body: RecvBody::new(stream, upload, connection),
        }
    }
}
