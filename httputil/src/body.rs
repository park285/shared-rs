use std::pin::pin;
use std::task::{Poll, ready};

use bytes::{Buf, BufMut, Bytes};
use http_body::Body;

#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum ReadError<E> {
    #[error("httputil: body exceeds limit: max_bytes={limit}")]
    TooLarge { limit: u64 },
    #[error("httputil: read body")]
    Body(#[source] E),
}

const READ_AHEAD_BYTES: u64 = 1 << 20;
const FRAMES_PER_TURN: usize = 128;

enum Accumulator {
    Empty,
    Single(Bytes),
    Multi(Vec<u8>),
}

impl Accumulator {
    fn push<D: Buf>(&mut self, mut data: D, capacity_hint: impl FnOnce() -> u64) {
        match self {
            Self::Empty => {
                *self = Self::Single(data.copy_to_bytes(data.remaining()));
            }
            Self::Single(first) => {
                let received = first.len() + data.remaining();
                let capacity = usize::try_from(capacity_hint())
                    .unwrap_or(received)
                    .max(received);
                let mut buffer = Vec::with_capacity(capacity);
                buffer.extend_from_slice(first);
                buffer.put(data);
                *self = Self::Multi(buffer);
            }
            Self::Multi(buffer) => {
                buffer.put(data);
            }
        }
    }

    fn finish(self) -> Bytes {
        match self {
            Self::Empty => Bytes::new(),
            Self::Single(chunk) => chunk,
            Self::Multi(buffer) => Bytes::from(buffer),
        }
    }
}

pub async fn read_limited<B: Body>(body: B, limit: u64) -> Result<Bytes, ReadError<B::Error>> {
    if body.size_hint().lower() > limit {
        return Err(ReadError::TooLarge { limit });
    }
    let mut body = pin!(body);
    let mut acc = Accumulator::Empty;
    let mut total: u64 = 0;
    std::future::poll_fn(|cx| {
        for _ in 0..FRAMES_PER_TURN {
            let Some(frame) = ready!(body.as_mut().poll_frame(cx)) else {
                return Poll::Ready(Ok(()));
            };
            let Ok(data) = frame.map_err(ReadError::Body)?.into_data() else {
                continue;
            };
            let length = data.remaining();
            if length == 0 {
                continue;
            }
            let chunk_len = u64::try_from(length).map_err(|_| ReadError::TooLarge { limit })?;
            total = total
                .checked_add(chunk_len)
                .ok_or(ReadError::TooLarge { limit })?;
            if total > limit {
                return Poll::Ready(Err(ReadError::TooLarge { limit }));
            }
            acc.push(data, || {
                total
                    + body
                        .size_hint()
                        .lower()
                        .min(READ_AHEAD_BYTES)
                        .min(limit - total)
            });
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await?;
    Ok(acc.finish())
}
