#[cfg(test)]
mod tests;

use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::watch;

use crate::connection::{
    CLOSE_FLUSH, ClientConfig, Connection, Response, client_endpoint, establish,
    handshake_deadline, start, within,
};
use crate::dial::{Failure, race, resolve};
use crate::error::{Error, Kind};

pub type GuardError = Box<dyn std::error::Error + Send + Sync>;

pub type GuardFuture<'a> = Pin<Box<dyn Future<Output = Result<(), GuardError>> + Send + 'a>>;

pub trait DialGuard: Send + Sync {
    fn check(&self, address: IpAddr) -> GuardFuture<'_>;
}

pub struct ClientOptions {
    pub host: String,
    pub port: u16,
    pub server_name: Option<String>,
    pub guard: Option<Arc<dyn DialGuard>>,
    pub handshake_timeout: Option<Duration>,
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

pub struct Client {
    config: ClientConfig,
    options: ClientOptions,
    cached: Mutex<Option<Arc<Connection>>>,
    dialing: tokio::sync::Mutex<()>,
    endpoints: Mutex<[Option<quinn::Endpoint>; 2]>,
    closed: watch::Sender<bool>,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("options", &self.options)
            .field("closed", &*self.closed.borrow())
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

impl Client {
    pub fn new(config: ClientConfig, options: ClientOptions) -> Self {
        Self {
            config,
            options,
            cached: Mutex::default(),
            dialing: tokio::sync::Mutex::new(()),
            endpoints: Mutex::default(),
            closed: watch::Sender::new(false),
        }
    }

    fn endpoints(&self) -> std::sync::MutexGuard<'_, [Option<quinn::Endpoint>; 2]> {
        self.endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn endpoint(&self, address: SocketAddr) -> Result<quinn::Endpoint, Error> {
        let mut endpoints = self.endpoints();
        if *self.closed.borrow() {
            return Err(closed());
        }
        let slot = &mut endpoints[usize::from(address.is_ipv6())];
        if let Some(endpoint) = slot {
            return Ok(endpoint.clone());
        }
        let endpoint = client_endpoint(address)?;
        *slot = Some(endpoint.clone());
        Ok(endpoint)
    }

    async fn attempt(&self, address: SocketAddr) -> Result<Connection, Failure> {
        if address.ip().to_canonical().is_unspecified() {
            return Err(Failure::Address(Error::new(
                Kind::Unusable,
                "unusable destination address",
            )));
        }
        if let Some(guard) = &self.options.guard {
            guard
                .check(address.ip())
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
                self.endpoints()[usize::from(address.is_ipv6())] = None;
            }
            Failure::Address(Error::wrapped(Kind::Failed, error))
        })?;
        establish(endpoint, connecting, None)
            .await
            .map_err(Failure::handshake)
    }

    async fn dial(&self) -> Result<Connection, Error> {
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
        if *self.closed.borrow() {
            return Err(closed());
        }
        Ok(self
            .cache()
            .as_ref()
            .filter(|connection| !connection.is_closed())
            .map(Arc::clone))
    }

    async fn connection(&self) -> Result<Arc<Connection>, Error> {
        if let Some(live) = self.live()? {
            return Ok(live);
        }
        let mut closing = self.closed.subscribe();
        let _turn = tokio::select! {
            turn = self.dialing.lock() => turn,
            _ = closing.wait_for(|closed| *closed) => return Err(closed()),
        };
        if let Some(live) = self.live()? {
            return Ok(live);
        }
        let fresh = tokio::select! {
            dialed = Box::pin(self.dial()) => Arc::new(dialed?),
            _ = closing.wait_for(|closed| *closed) => return Err(closed()),
        };
        let mut cached = self.cache();
        if *self.closed.borrow() {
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

    pub async fn send(
        &self,
        request: &http::Request<()>,
        body: &[Bytes],
    ) -> Result<Response, Error> {
        let connection = self.connection().await?;
        match Arc::clone(&connection).send(request.clone(), body).await {
            Err(error) if error.kind() == Kind::Unprocessed => {
                self.forget(&connection);
                let fresh = self.connection().await?;
                fresh.send(request.clone(), body).await
            }
            outcome => outcome,
        }
    }

    fn begin_close(&self) -> [Option<quinn::Endpoint>; 2] {
        self.closed.send_replace(true);
        let connection = self.cache().take();
        if let Some(connection) = connection {
            connection.close();
        }
        let endpoints = std::mem::take(&mut *self.endpoints());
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
