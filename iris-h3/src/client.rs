#[cfg(test)]
mod tests;

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::Mutex;

use crate::connection::{ClientConfig, Connection, Response, connect};
use crate::error::{Error, Kind};

pub type GuardError = Box<dyn std::error::Error + Send + Sync>;

pub type GuardFuture<'a> = Pin<Box<dyn Future<Output = Result<(), GuardError>> + Send + 'a>>;

pub trait DialGuard: Send + Sync {
    fn check(&self, address: IpAddr) -> GuardFuture<'_>;
}

pub fn select_address(addresses: &[SocketAddr], want_ipv6: bool) -> Option<SocketAddr> {
    addresses
        .iter()
        .find(|address| address.is_ipv6() == want_ipv6)
        .or_else(|| addresses.first())
        .copied()
}

pub async fn resolve(host: &str, port: u16, want_ipv6: bool) -> Result<SocketAddr, Error> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| Error::new(Kind::Resolve, format!("lookup IP address: {error}")))?
        .collect();
    select_address(&addresses, want_ipv6)
        .ok_or_else(|| Error::new(Kind::Resolve, format!("no addresses for {host}")))
}

pub struct ClientOptions {
    pub host: String,
    pub port: u16,
    pub server_name: Option<String>,
    pub guard: Option<Arc<dyn DialGuard>>,
    pub handshake_timeout: Option<Duration>,
}

pub struct Client {
    config: ClientConfig,
    options: ClientOptions,
    cached: Mutex<Option<Arc<Connection>>>,
}

fn copy(request: &http::Request<()>) -> http::Request<()> {
    let mut copied = http::Request::new(());
    *copied.method_mut() = request.method().clone();
    *copied.uri_mut() = request.uri().clone();
    *copied.version_mut() = request.version();
    *copied.headers_mut() = request.headers().clone();
    copied
}

impl Client {
    pub fn new(config: ClientConfig, options: ClientOptions) -> Self {
        Self {
            config,
            options,
            cached: Mutex::new(None),
        }
    }

    async fn address(&self) -> Result<SocketAddr, Error> {
        let host = &self.options.host;
        let address = resolve(host, self.options.port, host.contains(':')).await?;
        let Some(guard) = &self.options.guard else {
            return Ok(address);
        };
        if address.ip().is_unspecified() {
            return Err(Error::new(Kind::Unusable, "unusable destination address"));
        }
        guard
            .check(address.ip())
            .await
            .map_err(|error| Error::new(Kind::Denied, error))?;
        Ok(address)
    }

    async fn dial(&self) -> Result<Connection, Error> {
        let address = self.address().await?;
        let server_name = self
            .options
            .server_name
            .as_deref()
            .unwrap_or(&self.options.host);
        connect(
            &self.config,
            address,
            server_name,
            self.options.handshake_timeout,
        )
        .await
    }

    async fn connection(&self) -> Result<Arc<Connection>, Error> {
        let mut cached = self.cached.lock().await;
        if let Some(connection) = cached.as_ref()
            && !connection.is_closed()
        {
            return Ok(Arc::clone(connection));
        }
        *cached = None;
        let fresh = Arc::new(self.dial().await?);
        *cached = Some(Arc::clone(&fresh));
        Ok(fresh)
    }

    async fn forget(&self, stale: &Arc<Connection>) {
        let mut cached = self.cached.lock().await;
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
        match Arc::clone(&connection).send(copy(request), body).await {
            Err(error) if error.kind() == Kind::Unprocessed => {
                self.forget(&connection).await;
                let fresh = self.connection().await?;
                fresh.send(copy(request), body).await
            }
            outcome => outcome,
        }
    }

    pub async fn close(&self) {
        let connection = self.cached.lock().await.take();
        if let Some(connection) = connection {
            connection.close_flushed().await;
        }
    }
}
