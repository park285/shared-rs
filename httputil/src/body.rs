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
            Self::TooLarge { limit } => {
                write!(formatter, "httputil: body exceeds limit: max_bytes={limit}")
            }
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

const READ_AHEAD_BYTES: u64 = 1 << 20;

pub async fn read_limited<B: Body>(body: B, limit: u64) -> Result<Bytes, ReadError<B::Error>> {
    if body.size_hint().lower() > limit {
        return Err(ReadError::TooLarge { limit });
    }
    let mut body = pin!(body);
    let mut first = Bytes::new();
    let mut joined: Option<BytesMut> = None;
    let mut total: u64 = 0;
    while let Some(frame) = body.frame().await {
        let Ok(mut data) = frame.map_err(ReadError::Body)?.into_data() else {
            continue;
        };
        let length = data.remaining();
        total = total.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
        if total > limit {
            return Err(ReadError::TooLarge { limit });
        }
        if length == 0 {
            continue;
        }
        if let Some(buffer) = &mut joined {
            buffer.put(data);
        } else if first.is_empty() {
            first = data.copy_to_bytes(length);
        } else {
            let received = first.len() + length;
            let expected = total
                .saturating_add(body.size_hint().lower().min(READ_AHEAD_BYTES))
                .min(limit);
            let mut buffer = BytesMut::with_capacity(usize::try_from(expected).unwrap_or(received));
            buffer.put(std::mem::take(&mut first));
            buffer.put(data);
            joined = Some(buffer);
        }
    }
    Ok(joined.map_or(first, BytesMut::freeze))
}
