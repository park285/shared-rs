use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h3::error::Code;
use http_body::{Body, Frame};
use tokio::time::Sleep;

use crate::error::{Error, Kind};

type Stream = h3::server::RequestStream<super::quic::Receiving, Bytes>;
type FramePoll = Poll<Option<Result<Frame<Bytes>, Error>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Data,
    Trailers,
    Done,
}

pub struct RequestBody {
    stream: Stream,
    deadline: Option<Pin<Box<Sleep>>>,
    stage: Stage,
}

impl fmt::Debug for RequestBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RequestBody")
            .field(
                "deadline",
                &self.deadline.as_ref().map(|sleep| sleep.deadline()),
            )
            .field("done", &self.is_end_stream())
            .finish_non_exhaustive()
    }
}

impl RequestBody {
    pub(super) fn new(stream: Stream, read_timeout: Option<Duration>) -> Self {
        Self {
            stream,
            deadline: read_timeout.map(|limit| Box::pin(tokio::time::sleep(limit))),
            stage: Stage::Data,
        }
    }

    fn expired(&mut self, context: &mut Context<'_>) -> bool {
        self.deadline
            .as_mut()
            .is_some_and(|deadline| deadline.as_mut().poll(context).is_ready())
    }

    fn finish(&mut self) {
        self.stage = Stage::Done;
        self.deadline = None;
    }

    fn poll_data_stage(&mut self, context: &mut Context<'_>) -> FramePoll {
        match self.stream.poll_recv_data(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(Some(mut data))) => {
                let chunk = data.copy_to_bytes(data.remaining());
                Poll::Ready(Some(Ok(Frame::data(chunk))))
            }
            Poll::Ready(Ok(None)) => {
                self.stage = Stage::Trailers;
                self.poll_trailers_stage(context)
            }
            Poll::Ready(Err(error)) => {
                self.stream.stop_sending(Code::H3_REQUEST_CANCELLED);
                self.finish();
                Poll::Ready(Some(Err(Error::caused(
                    Kind::Failed,
                    "h3 request body",
                    error,
                ))))
            }
        }
    }

    fn poll_trailers_stage(&mut self, context: &mut Context<'_>) -> FramePoll {
        match self.stream.poll_recv_trailers(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(Some(trailers))) => {
                self.finish();
                Poll::Ready(Some(Ok(Frame::trailers(trailers))))
            }
            Poll::Ready(Ok(None)) => {
                self.finish();
                Poll::Ready(None)
            }
            Poll::Ready(Err(error)) => {
                self.stream.stop_sending(Code::H3_REQUEST_CANCELLED);
                self.finish();
                Poll::Ready(Some(Err(Error::caused(
                    Kind::Failed,
                    "h3 request body",
                    error,
                ))))
            }
        }
    }
}

impl Drop for RequestBody {
    fn drop(&mut self) {
        if self.stage != Stage::Done {
            self.stream.stop_sending(Code::H3_NO_ERROR);
        }
    }
}

impl Body for RequestBody {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        let this = self.get_mut();
        if this.stage == Stage::Done {
            return Poll::Ready(None);
        }
        if this.expired(context) {
            this.stream.stop_sending(Code::H3_REQUEST_CANCELLED);
            this.finish();
            let error = Error::new(Kind::TimedOut, "request body read timed out");
            return Poll::Ready(Some(Err(error)));
        }
        match this.stage {
            Stage::Data => this.poll_data_stage(context),
            Stage::Trailers => this.poll_trailers_stage(context),
            Stage::Done => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.stage == Stage::Done
    }
}
