#[cfg(test)]
mod tests;

use std::fmt;
use std::future::{Future, poll_fn};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::{Pin, pin};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use bytes::Bytes;
use http_body::Body;
use tokio::sync::watch;

use crate::connection::{
    CLOSE_FLUSH, ClientConfig, Connection, Response, SendOutcome, client_endpoint, establish,
    handshake_deadline, start, within,
};
use crate::dial::{Failure, race, resolve};
use crate::error::{Error, Kind, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CanonicalIp(IpAddr);

impl CanonicalIp {
    pub fn try_new(ip: IpAddr) -> Result<Self, Error> {
        let canonical = ip.to_canonical();
        if canonical.is_unspecified() {
            return Err(Error::new(Kind::Unusable, "unusable destination address"));
        }
        Ok(Self(canonical))
    }

    pub const fn as_ip(&self) -> IpAddr {
        self.0
    }
}

impl fmt::Display for CanonicalIp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl From<CanonicalIp> for IpAddr {
    fn from(ip: CanonicalIp) -> Self {
        ip.0
    }
}

pub type GuardError = Box<dyn std::error::Error + Send + Sync>;

pub type GuardFuture<'a> = Pin<Box<dyn Future<Output = Result<(), GuardError>> + Send + 'a>>;

pub trait DialGuard: Send + Sync {
    fn check(&self, ip: CanonicalIp) -> GuardFuture<'_>;
}

#[non_exhaustive]
pub struct ClientOptions {
    pub host: String,
    pub port: u16,
    pub server_name: Option<String>,
    pub guard: Option<Arc<dyn DialGuard>>,
    pub handshake_timeout: Option<Duration>,
}

impl ClientOptions {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            server_name: None,
            guard: None,
            handshake_timeout: None,
        }
    }
}

impl fmt::Debug for ClientOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientOptions")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("server_name", &self.server_name)
            .field("guard", &self.guard.is_some())
            .field("handshake_timeout", &self.handshake_timeout)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct ClientEndpoint(quinn::Endpoint);

impl ClientEndpoint {
    pub fn bind(local: SocketAddr) -> std::io::Result<Self> {
        quinn::Endpoint::client(local).map(Self)
    }

    pub fn client(&self, config: ClientConfig, options: ClientOptions) -> Client {
        Client::with_endpoints(config, options, Endpoints::Shared(self.0.clone()))
    }
}

enum Endpoints {
    Private([Option<quinn::Endpoint>; 2]),
    Shared(quinn::Endpoint),
}

impl Default for Endpoints {
    fn default() -> Self {
        Self::Private([None, None])
    }
}

pub struct Client {
    config: ClientConfig,
    options: ClientOptions,
    cached: Mutex<Option<Arc<Connection>>>,
    dialing: tokio::sync::Mutex<()>,
    endpoints: Mutex<Endpoints>,
    closed: watch::Sender<bool>,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("options", &self.options)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

fn closed() -> Error {
    Error::new(Kind::Closed, "h3 client closed")
}

fn dial_host(host: &str) -> (&str, bool) {
    if let Some(bare) = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        && Ipv6Addr::from_str(bare).is_ok()
    {
        return (bare, true);
    }
    (host, Ipv6Addr::from_str(host).is_ok())
}

type Exchange<B> = Pin<Box<dyn Future<Output = Result<Response, SendOutcome<B>>> + Send>>;

fn start_exchange<B>(connection: Arc<Connection>, head: http::Request<()>, body: B) -> Exchange<B>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Source>,
{
    Box::pin(connection.send_retryable(head, body))
}

impl Client {
    pub fn new(config: ClientConfig, options: ClientOptions) -> Self {
        Self::with_endpoints(config, options, Endpoints::default())
    }

    fn with_endpoints(config: ClientConfig, options: ClientOptions, endpoints: Endpoints) -> Self {
        Self {
            config,
            options,
            cached: Mutex::default(),
            dialing: tokio::sync::Mutex::new(()),
            endpoints: Mutex::new(endpoints),
            closed: watch::Sender::new(false),
        }
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    fn endpoints(&self) -> std::sync::MutexGuard<'_, Endpoints> {
        self.endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn endpoint(&self, address: SocketAddr) -> Result<quinn::Endpoint, Error> {
        let mut endpoints = self.endpoints();
        if self.is_closed() {
            return Err(closed());
        }
        let slots = match &mut *endpoints {
            Endpoints::Shared(endpoint) => return Ok(endpoint.clone()),
            Endpoints::Private(slots) => slots,
        };
        let slot = &mut slots[usize::from(address.is_ipv6())];
        if let Some(endpoint) = slot {
            return Ok(endpoint.clone());
        }
        let endpoint = client_endpoint(&self.config, address)?;
        *slot = Some(endpoint.clone());
        Ok(endpoint)
    }

    async fn attempt(&self, address: SocketAddr) -> Result<Connection, Failure> {
        let ip = CanonicalIp::try_new(address.ip()).map_err(Failure::Address)?;
        if let Some(guard) = &self.options.guard {
            guard
                .check(ip)
                .await
                .map_err(|error| Failure::Address(Error::wrapped(Kind::Denied, error)))?;
        }
        let server_name = self
            .options
            .server_name
            .as_deref()
            .unwrap_or_else(|| dial_host(&self.options.host).0);
        let endpoint = self.endpoint(address).map_err(|error| {
            if error.kind() == Kind::Closed {
                Failure::Final(error)
            } else {
                Failure::Address(error)
            }
        })?;
        let connecting = start(&endpoint, &self.config, address, server_name).map_err(|error| {
            if matches!(error, quinn::ConnectError::EndpointStopping) {
                self.clear_stopping_endpoint(address);
            }
            Failure::Address(Error::wrapped(Kind::Failed, error))
        })?;
        establish(endpoint, connecting)
            .await
            .map_err(Failure::handshake)
    }

    fn clear_stopping_endpoint(&self, address: SocketAddr) {
        let mut endpoints = self.endpoints();
        if let Endpoints::Private(slots) = &mut *endpoints {
            slots[usize::from(address.is_ipv6())] = None;
        }
    }

    async fn dial(&self) -> Result<Connection, Error> {
        if self.config.resizes_udp_payloads() && matches!(*self.endpoints(), Endpoints::Shared(_)) {
            return Err(Error::new(
                Kind::Config,
                "a shared h3 client endpoint keeps the default max_udp_payload_size",
            ));
        }
        let deadline = handshake_deadline(self.options.handshake_timeout);
        within(deadline, async {
            let (host, prefer_ipv6) = dial_host(&self.options.host);
            let addresses = resolve(host, self.options.port, prefer_ipv6).await?;
            race(&addresses, |address| self.attempt(address)).await
        })
        .await
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Option<Arc<Connection>>> {
        self.cached.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn live(&self) -> Result<Option<Arc<Connection>>, Error> {
        if self.is_closed() {
            return Err(closed());
        }
        Ok(self
            .cache()
            .as_ref()
            .filter(|connection| !connection.is_closed())
            .map(Arc::clone))
    }

    async fn unless_closed<T>(&self, work: impl Future<Output = T>) -> Result<T, Error> {
        let mut closing = self.closed.subscribe();
        let mut closing = pin!(closing.wait_for(|closed| *closed));
        let mut work = pin!(work);
        poll_fn(|context| {
            if closing.as_mut().poll(context).is_ready() {
                return Poll::Ready(Err(closed()));
            }
            work.as_mut().poll(context).map(Ok)
        })
        .await
    }

    async fn connection(&self) -> Result<Arc<Connection>, Error> {
        if let Some(live) = self.live()? {
            return Ok(live);
        }
        let dialed: Pin<Box<dyn Future<Output = Result<Arc<Connection>, Error>> + Send + '_>> =
            Box::pin(self.dial_shared());
        dialed.await
    }

    async fn dial_shared(&self) -> Result<Arc<Connection>, Error> {
        let _turn = self.unless_closed(self.dialing.lock()).await?;
        if let Some(live) = self.live()? {
            return Ok(live);
        }
        let fresh = Arc::new(self.unless_closed(self.dial()).await??);
        let mut cached = self.cache();
        if self.is_closed() {
            drop(cached);
            fresh.close_flushed().await;
            return Err(closed());
        }
        *cached = Some(Arc::clone(&fresh));
        Ok(fresh)
    }

    fn forget(&self, stale: &Arc<Connection>) {
        let mut cached = self.cache();
        if cached
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, stale))
        {
            *cached = None;
        }
    }

    pub async fn send<B>(&self, request: http::Request<B>) -> Result<Response, Error>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Source>,
    {
        let (parts, body) = request.into_parts();
        let head = http::Request::from_parts(parts, ());
        let connection = self.connection().await?;
        match start_exchange(Arc::clone(&connection), head.clone(), body).await {
            Ok(response) => Ok(response),
            Err(SendOutcome::Unprocessed {
                body: Some(body), ..
            }) => {
                self.forget(&connection);
                let fresh = self.connection().await?;
                start_exchange(fresh, head, body)
                    .await
                    .map_err(SendOutcome::into_error)
            }
            Err(other) => {
                let error = other.into_error();
                if matches!(error.kind(), Kind::Unprocessed) {
                    self.forget(&connection);
                }
                Err(error)
            }
        }
    }

    fn begin_close(&self) -> [Option<quinn::Endpoint>; 2] {
        self.closed.send_replace(true);
        let connection = self.cache().take();
        if let Some(connection) = connection {
            connection.close();
        }
        let Endpoints::Private(endpoints) = std::mem::take(&mut *self.endpoints()) else {
            return [None, None];
        };
        for endpoint in endpoints.iter().flatten() {
            endpoint.close(0_u32.into(), b"");
        }
        endpoints
    }

    pub async fn close(&self) {
        let endpoints = self.begin_close();
        for endpoint in endpoints.into_iter().flatten() {
            let _ = tokio::time::timeout(CLOSE_FLUSH, endpoint.wait_idle()).await;
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.begin_close();
    }
}
