use std::{fmt, io};

use http::StatusCode;

const CA_REQUIRED: &str = "healthprobe: HEALTHCHECK_CA_CERT_FILE is required for https";
const CANCELLED: &str = "healthprobe: TLS setup was cancelled by runtime shutdown";
const IDENTITY_UNSUPPORTED: &str =
    "healthprobe: HEALTHCHECK_CLIENT_CERT_FILE and HEALTHCHECK_CLIENT_KEY_FILE are not supported";

#[derive(Debug)]
pub enum Error {
    Url(UrlError),
    Client(ClientError),
    Build(http::Error),
    Request { target: String, cause: Cause },
    Body { target: String, cause: Cause },
    Status { target: String, status: StatusCode },
}

#[derive(Debug)]
pub enum UrlError {
    Parse(http::uri::InvalidUri),
    Scheme(String),
    MissingHost,
}

#[derive(Debug)]
pub enum ClientError {
    IdentityUnsupported,
    CaRequired,
    Tls(iris_h3::Error),
    Cancelled,
}

#[derive(Debug)]
pub enum Cause {
    Deadline,
    TooLarge,
    Connect(io::Error),
    Http1(hyper::Error),
    Http3(iris_h3::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => f.write_str("validate url"),
            Self::Client(_) => f.write_str("client"),
            Self::Build(_) => f.write_str("build request"),
            Self::Request { target, .. } => write!(f, "request {target}"),
            Self::Body { target, .. } => write!(f, "read body {target}"),
            Self::Status { target, status } => write!(f, "{target} status: {}", status.as_u16()),
        }
    }
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(_) => f.write_str("parse url"),
            Self::Scheme(scheme) => write!(f, "unsupported url scheme: {scheme}"),
            Self::MissingHost => f.write_str("url missing host"),
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IdentityUnsupported => f.write_str(IDENTITY_UNSUPPORTED),
            Self::CaRequired => f.write_str(CA_REQUIRED),
            Self::Tls(error) => error.fmt(f),
            Self::Cancelled => f.write_str(CANCELLED),
        }
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Deadline => f.write_str("deadline exceeded"),
            Self::TooLarge => f.write_str("healthprobe: response body exceeds limit"),
            Self::Connect(error) => error.fmt(f),
            Self::Http1(error) => error.fmt(f),
            Self::Http3(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Url(error) => Some(error),
            Self::Client(ClientError::Tls(error)) => Some(error),
            Self::Client(error) => Some(error),
            Self::Build(error) => Some(error),
            Self::Request { cause, .. } | Self::Body { cause, .. } => Some(cause.as_source()),
            Self::Status { .. } => None,
        }
    }
}

impl std::error::Error for UrlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(error) => Some(error),
            Self::Scheme(_) | Self::MissingHost => None,
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tls(error) => error.source(),
            Self::IdentityUnsupported | Self::CaRequired | Self::Cancelled => None,
        }
    }
}

impl Cause {
    fn as_source(&self) -> &(dyn std::error::Error + 'static) {
        match self {
            Self::Connect(error) => error,
            Self::Http1(error) => error,
            Self::Http3(error) => error,
            Self::Deadline | Self::TooLarge => self,
        }
    }
}

impl std::error::Error for Cause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) => error.source(),
            Self::Http1(error) => error.source(),
            Self::Http3(error) => error.source(),
            Self::Deadline | Self::TooLarge => None,
        }
    }
}
