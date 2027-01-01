use http::{HeaderName, StatusCode};
use httputil::ReadError;

use super::error::{Cause, Error};
use super::target::TargetUrl;

pub(super) const API_KEY: HeaderName = HeaderName::from_static("x-api-key");

pub(super) const BODY_LIMIT: u64 = 64 << 10;

pub(super) fn succeeded(target: &TargetUrl, status: StatusCode) -> Result<(), Error> {
    if status.is_success() {
        return Ok(());
    }
    Err(Error::Status {
        target: target.redacted().to_owned(),
        status,
    })
}

pub(super) fn request_error(target: &TargetUrl, cause: Cause) -> Error {
    Error::Request {
        target: target.redacted().to_owned(),
        cause,
    }
}

pub(super) fn read_error<E>(
    target: &TargetUrl,
    error: ReadError<E>,
    cause: impl FnOnce(E) -> Cause,
) -> Error {
    Error::Body {
        target: target.redacted().to_owned(),
        cause: match error {
            ReadError::TooLarge { .. } => Cause::TooLarge,
            ReadError::Body(error) => cause(error),
        },
    }
}
