use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use h3::error::{Code, StreamError};
use http::header::CONTENT_LENGTH;
use http::{HeaderValue, StatusCode};
use http_body::{Body, Frame};
use http_body_util::BodyExt;

use super::quic::{self, Pending};

type Sender = h3::server::RequestStream<quic::Sending, Bytes>;

pub(super) struct Responder {
    sender: Sender,
    peer: quinn::Connection,
    write_timeout: Option<Duration>,
    pending: Arc<Pending>,
}

async fn written(
    write: impl Future<Output = Result<(), StreamError>>,
    limit: Option<Duration>,
    pending: &Pending,
) -> bool {
    let Some(limit) = limit else {
        return write.await.is_ok();
    };
    tokio::time::timeout(limit, write).await.map_or_else(
        |_| {
            pending.write_timed_out();
            false
        },
        |result| result.is_ok(),
    )
}

async fn next_frame<B>(body: &mut B) -> Option<Result<Frame<Bytes>, ()>>
where
    B: Body<Data = Bytes> + Unpin,
{
    BodyExt::frame(body)
        .await
        .map(|result| result.map_err(|_| ()))
}

fn set_content_length<B: Body>(parts: &mut http::response::Parts, body: &B) {
    if !parts.headers.contains_key(CONTENT_LENGTH)
        && let Some(length) = body.size_hint().exact()
    {
        parts
            .headers
            .insert(CONTENT_LENGTH, HeaderValue::from(length));
    }
}

fn carries_body(status: StatusCode) -> bool {
    !(status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED)
}

impl Responder {
    pub(super) const fn new(
        sender: Sender,
        peer: quinn::Connection,
        write_timeout: Option<Duration>,
        pending: Arc<Pending>,
    ) -> Self {
        Self {
            sender,
            peer,
            write_timeout,
            pending,
        }
    }

    async fn head(&mut self, parts: http::response::Parts) -> bool {
        let head = http::Response::from_parts(parts, ());
        written(
            self.sender.send_response(head),
            self.write_timeout,
            &self.pending,
        )
        .await
    }

    async fn frame(&mut self, frame: Frame<Bytes>) -> bool {
        let (limit, pending) = (self.write_timeout, &self.pending);
        match frame.into_data() {
            Ok(chunk) => {
                chunk.is_empty() || written(self.sender.send_data(chunk), limit, pending).await
            }
            Err(frame) => match frame.into_trailers() {
                Ok(trailers) => {
                    trailers.is_empty()
                        || written(self.sender.send_trailers(trailers), limit, pending).await
                }
                Err(_) => true,
            },
        }
    }

    async fn stream<B>(&mut self, body: &mut B) -> bool
    where
        B: Body<Data = Bytes> + Unpin,
    {
        let peer = self.peer.clone();
        let mut lost = pin!(peer.closed());
        loop {
            let frame = tokio::select! {
                biased;
                frame = next_frame(body) => frame,
                _ = &mut lost => return false,
            };
            let Some(frame) = frame else {
                return true;
            };
            let Ok(frame) = frame else {
                self.sender.stop_stream(Code::H3_INTERNAL_ERROR);
                return false;
            };
            if !self.frame(frame).await {
                return false;
            }
            tokio::task::consume_budget().await;
        }
    }

    pub(super) async fn send<B>(mut self, head_only: bool, response: http::Response<B>)
    where
        B: Body<Data = Bytes> + Send + Unpin + 'static,
    {
        let (mut parts, mut body) = response.into_parts();
        let has_body = carries_body(parts.status);
        if has_body {
            set_content_length(&mut parts, &body);
        }
        if !self.head(parts).await {
            return;
        }
        if has_body && !head_only && !self.stream(&mut body).await {
            return;
        }
        written(self.sender.finish(), self.write_timeout, &self.pending).await;
        drop(body);
    }
}
