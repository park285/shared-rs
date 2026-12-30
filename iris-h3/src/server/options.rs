use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;
use std::time::Duration;

use tokio::time::Instant;

use super::peers::PEER_SHARE;
use crate::certificate::{DEFAULT_RELOAD_INTERVAL, Reload};
use crate::connection::QuicSettings;
use crate::error::{Error, Kind};
use crate::pemfile::KeyFileAccess;

const DEFAULT_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_CONCURRENT_STREAMS: NonZeroU32 = NonZeroU32::new(64).unwrap();

#[derive(Debug)]
#[non_exhaustive]
pub struct ServerOptions {
    pub address: SocketAddr,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
    pub key_file_access: KeyFileAccess,
    pub client_ca_file: Option<PathBuf>,
    pub periodic_reload: bool,
    pub reload_interval: Duration,
    pub quic: QuicSettings,
    pub header_read_timeout: Duration,
    pub body_read_timeout: Option<Duration>,
    pub write_timeout: Option<Duration>,
    pub max_connections: NonZeroUsize,
    pub max_connections_per_peer: NonZeroUsize,
    pub max_concurrent_streams: NonZeroU32,
    pub max_pending_heads: Option<NonZeroUsize>,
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
            key_file_access: KeyFileAccess::default(),
            client_ca_file: None,
            periodic_reload: true,
            reload_interval: DEFAULT_RELOAD_INTERVAL,
            quic: QuicSettings {
                keep_alive: None,
                ..QuicSettings::STACK
            },
            header_read_timeout: DEFAULT_HEADER_READ_TIMEOUT,
            body_read_timeout: Some(DEFAULT_BODY_READ_TIMEOUT),
            write_timeout: None,
            max_connections,
            max_connections_per_peer: NonZeroUsize::new(max_connections.get() / PEER_SHARE)
                .unwrap_or(NonZeroUsize::MIN),
            max_concurrent_streams: DEFAULT_CONCURRENT_STREAMS,
            max_pending_heads: None,
        }
    }

    pub(super) fn validate(&self) -> Result<Option<Reload>, Error> {
        let zero = |limit: Option<Duration>| limit.is_some_and(|limit| limit.is_zero());
        let refused = if self.periodic_reload && self.reload_interval.is_zero() {
            "h3 certificate reload interval must be positive"
        } else if self.header_read_timeout.is_zero() {
            "h3 header read timeout must be positive"
        } else if zero(self.body_read_timeout) {
            "h3 body read timeout must be positive; use None to disable it"
        } else if zero(self.write_timeout) {
            "h3 write timeout must be positive; use None to disable it"
        } else if zero(self.quic.keep_alive) {
            "h3 keep-alive interval must be positive; use None to disable it"
        } else if self
            .quic
            .idle_timeout
            .is_some_and(|limit| limit.as_millis() == 0)
        {
            "h3 idle timeout must be at least one millisecond"
        } else if !self.periodic_reload {
            return Ok(None);
        } else if let Some(first) = Instant::now().checked_add(self.reload_interval) {
            return Ok(Some(Reload {
                first,
                interval: self.reload_interval,
            }));
        } else {
            "h3 certificate reload interval is too large"
        };
        Err(Error::new(Kind::Config, refused))
    }
}
