use std::task::{Context, Poll, ready};

use bytes::Bytes;
use h3::error::Code;
use h3::quic::{
    self, BidiStream as _, ConnectionErrorIncoming, SendStream as _, StreamErrorIncoming, StreamId,
    WriteBuf,
};

#[derive(Clone)]
pub struct Requests<T>(T);

impl Requests<h3_quinn::Connection> {
    pub fn new(connection: quinn::Connection) -> Self {
        Self(h3_quinn::Connection::new(connection))
    }
}

impl<T> quic::OpenStreams<Bytes> for Requests<T>
where
    T: quic::OpenStreams<Bytes, BidiStream = h3_quinn::BidiStream<Bytes>>,
{
    type BidiStream = RequestStream;
    type SendStream = T::SendStream;

    fn poll_open_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<RequestStream, StreamErrorIncoming>> {
        self.0.poll_open_bidi(context).map_ok(RequestStream::new)
    }

    fn poll_open_send(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<T::SendStream, StreamErrorIncoming>> {
        self.0.poll_open_send(context)
    }

    fn close(&mut self, code: Code, reason: &[u8]) {
        self.0.close(code, reason);
    }
}

impl quic::Connection<Bytes> for Requests<h3_quinn::Connection> {
    type RecvStream = h3_quinn::RecvStream;
    type OpenStreams = Requests<h3_quinn::OpenStreams>;

    fn poll_accept_recv(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<h3_quinn::RecvStream, ConnectionErrorIncoming>> {
        quic::Connection::<Bytes>::poll_accept_recv(&mut self.0, context)
    }

    fn poll_accept_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<RequestStream, ConnectionErrorIncoming>> {
        self.0.poll_accept_bidi(context).map_ok(RequestStream::new)
    }

    fn opener(&self) -> Self::OpenStreams {
        Requests(quic::Connection::<Bytes>::opener(&self.0))
    }
}

pub struct RequestStream {
    send: RequestSend,
    recv: h3_quinn::RecvStream,
}

impl RequestStream {
    fn new(stream: h3_quinn::BidiStream<Bytes>) -> Self {
        let (stream, recv) = stream.split();
        Self {
            send: RequestSend {
                stream,
                finished: false,
            },
            recv,
        }
    }
}

impl quic::BidiStream<Bytes> for RequestStream {
    type SendStream = RequestSend;
    type RecvStream = h3_quinn::RecvStream;

    fn split(self) -> (RequestSend, h3_quinn::RecvStream) {
        (self.send, self.recv)
    }
}

impl quic::SendStream<Bytes> for RequestStream {
    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        self.send.poll_ready(context)
    }

    fn send_data<T: Into<WriteBuf<Bytes>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
        self.send.send_data(data)
    }

    fn poll_finish(&mut self, context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        self.send.poll_finish(context)
    }

    fn reset(&mut self, reset_code: u64) {
        self.send.reset(reset_code);
    }

    fn send_id(&self) -> StreamId {
        self.send.send_id()
    }
}

impl quic::RecvStream for RequestStream {
    type Buf = Bytes;

    fn poll_data(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Option<Bytes>, StreamErrorIncoming>> {
        self.recv.poll_data(context)
    }

    fn stop_sending(&mut self, error_code: u64) {
        self.recv.stop_sending(error_code);
    }

    fn recv_id(&self) -> StreamId {
        self.recv.recv_id()
    }
}

pub struct RequestSend {
    stream: h3_quinn::SendStream<Bytes>,
    finished: bool,
}

impl Drop for RequestSend {
    fn drop(&mut self) {
        if !self.finished {
            self.stream.reset(Code::H3_REQUEST_CANCELLED.value());
        }
    }
}

impl quic::SendStream<Bytes> for RequestSend {
    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        self.stream.poll_ready(context)
    }

    fn send_data<T: Into<WriteBuf<Bytes>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
        self.stream.send_data(data)
    }

    fn poll_finish(&mut self, context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        ready!(self.stream.poll_finish(context))?;
        self.finished = true;
        Poll::Ready(Ok(()))
    }

    fn reset(&mut self, reset_code: u64) {
        self.stream.reset(reset_code);
    }

    fn send_id(&self) -> StreamId {
        self.stream.send_id()
    }
}
