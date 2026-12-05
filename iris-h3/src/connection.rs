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
use quinn::crypto::rustls::{HandshakeData, QuicClientConfig};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::{Error, Kind, Source};
use crate::roots::Roots;
use crate::verifier::Verifier;

const ALPN_H3: &[u8] = b"h3";
const CLOSE_FLUSH: Duration = Duration::from_millis(100);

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

pub fn client_config(roots: &Roots, settings: QuicSettings) -> Result<ClientConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Verifier::new(roots, Arc::clone(&provider)).map_err(config_error)?;
    let mut crypto = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(config_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    crypto.alpn_protocols = vec![ALPN_H3.to_vec()];
    let quic = QuicClientConfig::try_from(crypto).map_err(config_error)?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic));
    config.transport_config(Arc::new(settings.transport()?));
    Ok(ClientConfig(config))
}

type Driver = DropGuard<JoinHandle<()>, fn(JoinHandle<()>)>;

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

fn stream_error(error: StreamError) -> Error {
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

pub async fn connect(
    config: &ClientConfig,
    address: SocketAddr,
    server_name: &str,
    handshake_timeout: Option<Duration>,
) -> Result<Connection, Error> {
    let deadline = handshake_deadline(handshake_timeout);
    let endpoint = client_endpoint(address)?;
    let connecting = start(&endpoint, config, address, server_name).map_err(failed)?;
    establish(endpoint, connecting, deadline).await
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
        let (driver, sender) = h3::client::new(h3_quinn::Connection::new(quic.clone()))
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

pub struct RecvBody {
    stream: h3::client::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>,
    _connection: Arc<Connection>,
}

impl fmt::Debug for RecvBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RecvBody").finish_non_exhaustive()
    }
}

impl RecvBody {
    pub async fn next(&mut self) -> Result<Option<Bytes>, Error> {
        let frame = std::future::poll_fn(|context| Pin::new(&mut *self).poll_frame(context)).await;
        frame
            .transpose()
            .map(|frame| frame.and_then(|frame| frame.into_data().ok()))
    }
}

impl Body for RecvBody {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        self.get_mut()
            .stream
            .poll_recv_data(context)
            .map(|received| match received {
                Ok(Some(mut data)) => Some(Ok(Frame::data(data.copy_to_bytes(data.remaining())))),
                Ok(None) => None,
                Err(error) => Some(Err(stream_error(error))),
            })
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

    pub async fn send(
        self: Arc<Self>,
        request: http::Request<()>,
        body: &[Bytes],
    ) -> Result<Response, Error> {
        let mut sender = self.sender.clone();
        let fail = stream_error;
        let mut stream = sender.send_request(request).await.map_err(fail)?;
        let uploaded = async {
            for chunk in body {
                stream.send_data(chunk.clone()).await?;
            }
            stream.finish().await
        }
        .await;
        match uploaded {
            Ok(()) | Err(StreamError::RemoteTerminate { .. }) => {}
            Err(error) => return Err(fail(error)),
        }
        let head = loop {
            let response = stream.recv_response().await.map_err(fail)?;
            if !response.status().is_informational() {
                break response.into_parts().0;
            }
        };
        Ok(Response {
            head,
            body: RecvBody {
                stream,
                _connection: self,
            },
        })
    }
}
