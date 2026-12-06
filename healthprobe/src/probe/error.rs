use std::io;

use http::StatusCode;

const CA_REQUIRED: &str = "healthprobe: HEALTHCHECK_CA_CERT_FILE is required for https";
const CANCELLED: &str = "healthprobe: TLS setup was cancelled by runtime shutdown";
const IDENTITY_UNSUPPORTED: &str =
    "healthprobe: HEALTHCHECK_CLIENT_CERT_FILE and HEALTHCHECK_CLIENT_KEY_FILE are not supported";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("validate url")]
    Url(#[from] UrlError),
    #[error("client")]
    Client(#[from] ClientError),
    #[error("build request")]
    Build(#[from] http::Error),
    #[error("request {target}")]
    Request {
        target: String,
        #[source]
        cause: Cause,
    },
    #[error("read body {target}")]
    Body {
        target: String,
        #[source]
        cause: Cause,
    },
    #[error("{target} status: {}", status.as_u16())]
    Status { target: String, status: StatusCode },
}

#[derive(Debug, thiserror::Error)]
pub enum UrlError {
    #[error("parse url")]
    Parse(#[from] http::uri::InvalidUri),
    #[error("unsupported url scheme: {0}")]
    Scheme(String),
    #[error("url missing host")]
    MissingHost,
    #[error("url fragment is not supported")]
    Fragment,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{IDENTITY_UNSUPPORTED}")]
    IdentityUnsupported,
    #[error("{CA_REQUIRED}")]
    CaRequired,
    #[error(transparent)]
    Tls(#[from] iris_h3::Error),
    #[error("{CANCELLED}")]
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum Cause {
    #[error("deadline exceeded")]
    Deadline,
    #[error("healthprobe: response body exceeds limit")]
    TooLarge,
    #[error(transparent)]
    Connect(#[from] io::Error),
    #[error(transparent)]
    Http1(#[from] hyper::Error),
    #[error(transparent)]
    Http3(#[from] iris_h3::Error),
}
