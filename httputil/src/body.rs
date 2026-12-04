use std::error::Error;
use std::fmt;
use std::pin::pin;

use bytes::{Buf, BufMut, Bytes, BytesMut};
use http_body::Body;
use http_body_util::BodyExt;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub enum ReadError<E> {
    TooLarge { limit: u64 },
    Body(E),
}

impl<E: fmt::Display> fmt::Display for ReadError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { limit } => write!(
                formatter,
                "httputil: response body exceeds limit: max_bytes={limit}"
            ),
            Self::Body(error) => write!(formatter, "httputil: read body: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for ReadError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::TooLarge { .. } => None,
            Self::Body(error) => Some(error),
        }
    }
}

pub async fn read_limited<B: Body>(body: B, limit: u64) -> Result<Bytes, ReadError<B::Error>> {
    if body.size_hint().lower() > limit {
        return Err(ReadError::TooLarge { limit });
    }
    let mut body = pin!(body);
    let mut collected = BytesMut::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(ReadError::Body)?.into_data() else {
            continue;
        };
        let total = collected.len().saturating_add(data.remaining());
        if u64::try_from(total).unwrap_or(u64::MAX) > limit {
            return Err(ReadError::TooLarge { limit });
        }
        collected.put(data);
    }
    Ok(collected.freeze())
}
