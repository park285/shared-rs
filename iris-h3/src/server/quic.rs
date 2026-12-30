use std::future::Future;
use std::mem;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h3::error::Code;
use h3::quic::{self, ConnectionErrorIncoming, StreamErrorIncoming, StreamId, WriteBuf};
use quinn::VarInt;
use tokio::sync::oneshot;
use tokio::time::Sleep;

use super::ServerActivity;

pub(super) type Delivery = Pin<Box<dyn Future<Output = ()> + Send>>;
type Opened = Result<(quinn::SendStream, quinn::RecvStream), quinn::ConnectionError>;
type Opening = Pin<Box<dyn Future<Output = Opened> + Send + Sync>>;

#[derive(Default)]
pub(super) struct Pending {
    connections: AtomicUsize,
    requests: AtomicUsize,
    deliveries: AtomicUsize,
    rejected_heads: AtomicU64,
    timed_out_writes: AtomicU64,
}

pub(super) struct Held {
    pending: Arc<Pending>,
    counter: fn(&Pending) -> &AtomicUsize,
}

impl Pending {
    fn hold(self: &Arc<Self>, counter: fn(&Self) -> &AtomicUsize) -> Held {
        counter(self).fetch_add(1, Ordering::AcqRel);
        Held {
            pending: Arc::clone(self),
            counter,
        }
    }

    pub(super) fn connection(self: &Arc<Self>) -> Held {
        self.hold(|pending| &pending.connections)
    }

    pub(super) fn request(self: &Arc<Self>) -> Held {
        self.hold(|pending| &pending.requests)
    }

    fn delivery(self: &Arc<Self>) -> Held {
        self.hold(|pending| &pending.deliveries)
    }

    pub(super) fn head_rejected(&self) {
        self.rejected_heads.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn write_timed_out(&self) {
        self.timed_out_writes.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (
            self.requests.load(Ordering::Acquire),
            self.deliveries.load(Ordering::Acquire),
        )
    }

    pub(super) fn activity(&self) -> ServerActivity {
        ServerActivity {
            connections: self.connections.load(Ordering::Acquire),
            rejected_heads: self.rejected_heads.load(Ordering::Relaxed),
            timed_out_writes: self.timed_out_writes.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        (self.counter)(&self.pending).fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(super) struct Deliveries {
    queued: Arc<Mutex<Vec<Delivery>>>,
    pending: Arc<Pending>,
}

impl Deliveries {
    pub(super) fn new(pending: Arc<Pending>) -> Self {
        Self {
            queued: Arc::default(),
            pending,
        }
    }

    fn track(&self, stream: &quinn::SendStream, released: oneshot::Receiver<()>) {
        let stopped = stream.stopped();
        let held = self.pending.delivery();
        let delivery: Delivery = Box::pin(async move {
            tokio::pin!(stopped);
            tokio::select! {
                _ = &mut stopped => {}
                reset = released => {
                    if reset.is_err() {
                        let _ = stopped.await;
                    }
                }
            }
            drop(held);
        });
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(delivery);
    }

    pub(super) fn take(&self) -> Vec<Delivery> {
        mem::take(&mut *self.queued.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn connection_error(error: quinn::ConnectionError) -> ConnectionErrorIncoming {
    match error {
        quinn::ConnectionError::ApplicationClosed(close) => {
            ConnectionErrorIncoming::ApplicationClose {
                error_code: close.error_code.into_inner(),
            }
        }
        quinn::ConnectionError::TimedOut => ConnectionErrorIncoming::Timeout,
        other => ConnectionErrorIncoming::Undefined(Arc::new(other)),
    }
}

fn stream_connection_error(error: quinn::ConnectionError) -> StreamErrorIncoming {
    StreamErrorIncoming::ConnectionErrorIncoming {
        connection_error: connection_error(error),
    }
}

fn read_error(error: quinn::ReadError) -> StreamErrorIncoming {
    match error {
        quinn::ReadError::Reset(code) => StreamErrorIncoming::StreamTerminated {
            error_code: code.into_inner(),
        },
        quinn::ReadError::ConnectionLost(lost) => stream_connection_error(lost),
        other => StreamErrorIncoming::Unknown(Box::new(other)),
    }
}

fn write_error(error: quinn::WriteError) -> StreamErrorIncoming {
    match error {
        quinn::WriteError::Stopped(code) => StreamErrorIncoming::StreamTerminated {
            error_code: code.into_inner(),
        },
        quinn::WriteError::ConnectionLost(lost) => stream_connection_error(lost),
        other => StreamErrorIncoming::Unknown(Box::new(other)),
    }
}

fn stream_id(id: quinn::StreamId) -> StreamId {
    StreamId::try_from(u64::from(id)).unwrap_or_else(|_| unreachable!("quinn stream ids fit h3"))
}

fn varint(code: u64) -> VarInt {
    VarInt::from_u64(code).expect("h3 error codes fit a QUIC varint")
}

pub(super) struct Connection {
    quic: quinn::Connection,
    uni: h3_quinn::Connection,
    accepting: Option<Opening>,
    opening: Option<Opening>,
    deliveries: Deliveries,
    write_stall_timeout: Duration,
}

impl Connection {
    pub(super) fn new(
        quic: quinn::Connection,
        deliveries: Deliveries,
        write_stall_timeout: Duration,
    ) -> Self {
        Self {
            uni: h3_quinn::Connection::new(quic.clone()),
            quic,
            accepting: None,
            opening: None,
            deliveries,
            write_stall_timeout,
        }
    }
}

fn opened(
    slot: &mut Option<Opening>,
    start: impl FnOnce() -> Opening,
    context: &mut Context<'_>,
) -> Poll<Opened> {
    let future = slot.get_or_insert_with(start);
    let result = ready!(future.as_mut().poll(context));
    *slot = None;
    Poll::Ready(result)
}

fn poll_open_bidi(
    connection: &quinn::Connection,
    slot: &mut Option<Opening>,
    deliveries: &Deliveries,
    write_stall_timeout: Duration,
    context: &mut Context<'_>,
) -> Poll<Result<Bidi, StreamErrorIncoming>> {
    let result = ready!(opened(
        slot,
        || {
            let quic = connection.clone();
            Box::pin(async move { quic.open_bi().await })
        },
        context,
    ));
    let (send, recv) = result.map_err(stream_connection_error)?;
    Poll::Ready(Ok(Bidi::new(
        send,
        recv,
        deliveries.clone(),
        write_stall_timeout,
    )))
}

impl quic::Connection<Bytes> for Connection {
    type RecvStream = h3_quinn::RecvStream;
    type OpenStreams = Opener;

    fn poll_accept_recv(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::RecvStream, ConnectionErrorIncoming>> {
        quic::Connection::<Bytes>::poll_accept_recv(&mut self.uni, context)
    }

    fn poll_accept_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::BidiStream, ConnectionErrorIncoming>> {
        let accepted = ready!(opened(
            &mut self.accepting,
            || {
                let quic = self.quic.clone();
                Box::pin(async move { quic.accept_bi().await })
            },
            context,
        ));
        let (send, recv) = accepted.map_err(connection_error)?;
        Poll::Ready(Ok(Bidi::new(
            send,
            recv,
            self.deliveries.clone(),
            self.write_stall_timeout,
        )))
    }

    fn opener(&self) -> Self::OpenStreams {
        Opener {
            quic: self.quic.clone(),
            uni: quic::Connection::<Bytes>::opener(&self.uni),
            opening: None,
            deliveries: self.deliveries.clone(),
            write_stall_timeout: self.write_stall_timeout,
        }
    }
}

impl quic::OpenStreams<Bytes> for Connection {
    type BidiStream = Bidi;
    type SendStream = h3_quinn::SendStream<Bytes>;

    fn poll_open_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
        poll_open_bidi(
            &self.quic,
            &mut self.opening,
            &self.deliveries,
            self.write_stall_timeout,
            context,
        )
    }

    fn poll_open_send(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
        quic::OpenStreams::<Bytes>::poll_open_send(&mut self.uni, context)
    }

    fn close(&mut self, code: Code, reason: &[u8]) {
        self.quic.close(varint(code.value()), reason);
    }
}

pub(super) struct Opener {
    quic: quinn::Connection,
    uni: h3_quinn::OpenStreams,
    opening: Option<Opening>,
    deliveries: Deliveries,
    write_stall_timeout: Duration,
}

impl quic::OpenStreams<Bytes> for Opener {
    type BidiStream = Bidi;
    type SendStream = h3_quinn::SendStream<Bytes>;

    fn poll_open_bidi(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
        poll_open_bidi(
            &self.quic,
            &mut self.opening,
            &self.deliveries,
            self.write_stall_timeout,
            context,
        )
    }

    fn poll_open_send(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
        quic::OpenStreams::<Bytes>::poll_open_send(&mut self.uni, context)
    }

    fn close(&mut self, code: Code, reason: &[u8]) {
        self.quic.close(varint(code.value()), reason);
    }
}

pub(super) struct Bidi {
    send: Sending,
    recv: Receiving,
}

impl Bidi {
    const fn new(
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        deliveries: Deliveries,
        write_stall_timeout: Duration,
    ) -> Self {
        Self {
            send: Sending {
                stream: send,
                writing: None,
                stall: Stall {
                    limit: write_stall_timeout,
                    timer: None,
                },
                deliveries,
                released: None,
                stage: Stage::Unanswered,
            },
            recv: Receiving { stream: recv },
        }
    }
}

impl quic::BidiStream<Bytes> for Bidi {
    type SendStream = Sending;
    type RecvStream = Receiving;

    fn split(mut self) -> (Sending, Receiving) {
        if matches!(self.send.stage, Stage::Unanswered) {
            self.send.stage = Stage::Handling;
        }
        (self.send, self.recv)
    }
}

impl quic::SendStream<Bytes> for Bidi {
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

impl quic::RecvStream for Bidi {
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

pub(super) struct Sending {
    stream: quinn::SendStream,
    writing: Option<WriteBuf<Bytes>>,
    stall: Stall,
    deliveries: Deliveries,
    released: Option<oneshot::Sender<()>>,
    stage: Stage,
}

struct Stall {
    limit: Duration,
    timer: Option<Pin<Box<Sleep>>>,
}

impl Stall {
    fn guard(
        &mut self,
        context: &mut Context<'_>,
        pending: &Pending,
        write: impl FnOnce(&mut Context<'_>) -> Poll<Result<usize, quinn::WriteError>>,
    ) -> Poll<Result<usize, StreamErrorIncoming>> {
        if let Poll::Ready(result) = write(context) {
            self.timer = None;
            return Poll::Ready(result.map_err(write_error));
        }
        let timer = self
            .timer
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(self.limit)));
        ready!(timer.as_mut().poll(context));
        pending.write_timed_out();
        Poll::Ready(Err(StreamErrorIncoming::Unknown(
            "h3 peer stopped reading the response".into(),
        )))
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Unanswered,
    Handling,
    Settled,
}

impl Drop for Sending {
    fn drop(&mut self) {
        let code = match self.stage {
            Stage::Unanswered => Code::H3_REQUEST_REJECTED,
            Stage::Handling => Code::H3_INTERNAL_ERROR,
            Stage::Settled => return,
        };
        let _ = self.stream.reset(varint(code.value()));
    }
}

impl quic::SendStream<Bytes> for Sending {
    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        if let Some(data) = self.writing.as_mut() {
            while data.has_remaining() {
                let written = ready!(self.stall.guard(
                    context,
                    &self.deliveries.pending,
                    |context| { Pin::new(&mut self.stream).poll_write(context, data.chunk()) }
                ))?;
                data.advance(written);
            }
        }
        if self.writing.take().is_some() && matches!(self.stage, Stage::Unanswered) {
            self.stage = Stage::Settled;
        }
        Poll::Ready(Ok(()))
    }

    fn send_data<T: Into<WriteBuf<Bytes>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
        if self.writing.is_some() {
            return Err(StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: ConnectionErrorIncoming::InternalError(
                    "h3 sent data before the stream was ready".to_owned(),
                ),
            });
        }
        self.writing = Some(data.into());
        Ok(())
    }

    fn poll_finish(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
        if let Err(error) = self.stream.finish() {
            return Poll::Ready(Err(StreamErrorIncoming::Unknown(Box::new(error))));
        }
        self.stage = Stage::Settled;
        let (release, released) = oneshot::channel();
        self.released = Some(release);
        self.deliveries.track(&self.stream, released);
        Poll::Ready(Ok(()))
    }

    fn reset(&mut self, reset_code: u64) {
        self.stage = Stage::Settled;
        let _ = self.stream.reset(varint(reset_code));
        if let Some(release) = self.released.take() {
            let _ = release.send(());
        }
    }

    fn send_id(&self) -> StreamId {
        stream_id(self.stream.id())
    }
}

pub(super) struct Receiving {
    stream: quinn::RecvStream,
}

impl quic::RecvStream for Receiving {
    type Buf = Bytes;

    fn poll_data(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Result<Option<Bytes>, StreamErrorIncoming>> {
        let read = pin!(self.stream.read_chunk(usize::MAX, true));
        let chunk = ready!(read.poll(context)).map_err(read_error)?;
        Poll::Ready(Ok(chunk.map(|chunk| chunk.bytes)))
    }

    fn stop_sending(&mut self, error_code: u64) {
        let _ = self.stream.stop(varint(error_code));
    }

    fn recv_id(&self) -> StreamId {
        stream_id(self.stream.id())
    }
}
