#[cfg(feature = "server")]
mod certificate;
mod client;
mod connection;
mod dial;
mod duplex;
mod error;
mod pemfile;
mod roots;
#[cfg(feature = "server")]
mod server;
#[cfg(test)]
mod testing;
#[cfg(feature = "x509")]
mod verifier;

#[cfg(feature = "server")]
pub use certificate::DEFAULT_RELOAD_INTERVAL;
pub use client::{
    CanonicalIp, Client, ClientEndpoint, ClientOptions, DialGuard, GuardError, GuardFuture,
};
pub use connection::{
    ClientConfig, ClientSettings, Connection, OpenRequest, QuicSettings, RecvBody, Response,
    client_config,
};
pub use dial::{candidates, connect, resolve};
pub use error::{Error, Kind};
#[cfg(feature = "server")]
pub use pemfile::KeyFileAccess;
pub use pemfile::read as read_pem_file;
pub use roots::TrustAnchors;
#[cfg(feature = "x509")]
pub use roots::{
    load_pinned_trust_anchors, load_trust_anchors, parse_pinned_trust_anchors, parse_trust_anchors,
};
#[cfg(feature = "server")]
pub use server::{
    Drained, RemoteAddr, RequestBody, Server, ServerActivity, ServerHandle, ServerOptions,
};
#[cfg(feature = "x509")]
pub use verifier::Verifier;
