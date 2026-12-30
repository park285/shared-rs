use std::assert_matches;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use h3::error::{Code, StreamError};
use http::StatusCode;
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use tokio::sync::{Notify, oneshot};

use super::{
    RequestBody, echo, post, post_head, raw_client, raw_quic, reply, request_headers_frame, start,
    start_with,
};
use crate::Kind;
use crate::testing::{Pair, accept, client, headers_frame, pair, read_all, server_endpoint};

#[tokio::test]
async fn a_request_whose_headers_time_out_is_rejected_without_closing_the_connection() {
    let identity = pair();
    let running = start(&identity, echo);
    let (mut sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut headless, mut answer) = quic.open_bi().await.expect("headless stream");
    headless
        .write_all(&[0x01, 0x10, 0x00])
        .await
        .expect("partial headers");
    let mut buffer = [0_u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(2), answer.read(&mut buffer))
        .await
        .expect("an answer before the deadline");
    assert!(
        matches!(
            read,
            Err(quinn::ReadError::Reset(code))
                if code.into_inner() == Code::H3_REQUEST_REJECTED.value()
        ),
        "{read:?}"
    );
    let mut after = sender
        .send_request(post_head(running.address, "/after"))
        .await
        .expect("request on the same connection");
    after.finish().await.expect("finish request");
    let response = after.recv_response().await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_panicking_handler_fails_only_its_own_request() {
    let identity = pair();
    let release = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let (on_release, on_enter) = (Arc::clone(&release), Arc::clone(&entered));
    let running = start(&identity, move |request: http::Request<RequestBody>| {
        let (release, entered) = (Arc::clone(&on_release), Arc::clone(&on_enter));
        async move {
            assert_ne!(request.uri().path(), "/panic", "handler failure");
            entered.notify_one();
            release.notified().await;
            reply(StatusCode::OK, "held")
        }
    });
    let (mut sender, _quic, driving) = raw_client(&identity, running.address).await;
    let mut held = sender
        .send_request(post_head(running.address, "/held"))
        .await
        .expect("held request");
    held.finish().await.expect("finish held request");
    entered.notified().await;
    let mut failing = sender
        .send_request(post_head(running.address, "/panic"))
        .await
        .expect("panicking request");
    failing.finish().await.expect("finish panicking request");
    let failed = failing.recv_response().await.err();
    assert!(
        matches!(
            failed,
            Some(StreamError::RemoteTerminate { code, .. }) if code == Code::H3_INTERNAL_ERROR
        ),
        "{failed:?}"
    );
    release.notify_one();
    let response = held.recv_response().await.expect("held response");
    assert_eq!(response.status(), StatusCode::OK);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

fn prefixed(first: u8, prefix_bits: u32, value: usize, out: &mut Vec<u8>) {
    let max = (1_usize << prefix_bits) - 1;
    if value < max {
        out.push(first | u8::try_from(value).expect("fits the prefix"));
        return;
    }
    out.push(first | u8::try_from(max).expect("prefix mask"));
    let mut rest = value - max;
    while rest >= 0x80 {
        out.push(u8::try_from(rest % 0x80).expect("seven bits") | 0x80);
        rest /= 0x80;
    }
    out.push(u8::try_from(rest).expect("seven bits"));
}

async fn assert_response(identity: &Pair, wire: &[u8], expected: StatusCode, body: &[u8]) {
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("replay address");
    let replay = async {
        let (peer, connection) = accept(&endpoint).await.expect("replay connection");
        let (mut send, mut recv) = peer.accept_bi().await.expect("replay stream");
        recv.read_to_end(4096).await.expect("complete request");
        send.write_all(wire).await.expect("replay response");
        send.finish().expect("response FIN");
        connection
    };
    let decode = async {
        let client = client(&identity.authority, address);
        let response = client.send(post(address, "/")).await.expect("response");
        assert_eq!(response.head.status, expected);
        assert_eq!(read_all(response.body).await, body);
    };
    tokio::pin!(replay, decode);
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(replay, decode);
    })
    .await
    .expect("response decoded");
}

#[tokio::test]
async fn malformed_trailers_fail_once_and_end_the_request_body() {
    let identity = pair();
    let running = start(&identity, |request| async move {
        let mut body = request.into_body();
        let error = body.frame().await.expect("trailer result").unwrap_err();
        assert_eq!(error.kind(), Kind::Failed);
        assert_matches!(
            std::error::Error::source(&error).and_then(|source| source.downcast_ref::<StreamError>()),
            Some(StreamError::StreamError { code, .. }) if *code == Code::H3_MESSAGE_ERROR
        );
        assert!(body.is_end_stream());
        assert!(body.frame().await.is_none());
        reply(StatusCode::BAD_REQUEST, "")
    });
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut send, mut recv) = quic.open_bi().await.expect("request stream");
    let mut wire = request_headers_frame(&format!("localhost:{}", running.address.port()));
    let uppercase_trailer = headers_frame(&[0, 0, 0x21, b'X', 0]);
    wire.extend_from_slice(&uppercase_trailer);
    send.write_all(&wire).await.expect("request and trailers");
    send.finish().expect("finish request");
    let response = tokio::time::timeout(Duration::from_secs(2), recv.read_to_end(4096))
        .await
        .expect("handler completed")
        .expect("response, not a reset");
    assert_response(&identity, &response, StatusCode::BAD_REQUEST, b"").await;
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_timed_out_request_body_is_stopped_while_the_handler_runs() {
    let identity = pair();
    let release = Arc::new(Notify::new());
    let gate = Arc::clone(&release);
    let running = start(&identity, move |request| {
        let gate = Arc::clone(&gate);
        async move {
            let mut body = request.into_body();
            let error = (&mut body).collect().await.expect_err("unfinished upload");
            assert_eq!(error.kind(), Kind::TimedOut);
            gate.notified().await;
            assert!(body.is_end_stream());
            assert!(body.frame().await.is_none());
            reply(StatusCode::REQUEST_TIMEOUT, "timed out")
        }
    });
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut send, mut recv) = quic.open_bi().await.expect("request stream");
    let mut wire = request_headers_frame(&format!("localhost:{}", running.address.port()));
    wire.extend_from_slice(b"\x00\x03abc");
    send.write_all(&wire).await.expect("partial upload");
    let code = tokio::time::timeout(Duration::from_secs(2), send.stopped())
        .await
        .expect("server stopped the upload before the handler returned")
        .expect("connection remains open")
        .expect("STOP_SENDING");
    assert_eq!(code.into_inner(), Code::H3_REQUEST_CANCELLED.value());
    assert_matches!(send.write(b"late").await, Err(quinn::WriteError::Stopped(reason)) if reason == code);
    release.notify_one();
    let response = tokio::time::timeout(Duration::from_secs(2), recv.read_to_end(4096))
        .await
        .expect("handler completed")
        .expect("response, not a reset");
    assert_response(
        &identity,
        &response,
        StatusCode::REQUEST_TIMEOUT,
        b"timed out",
    )
    .await;
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn dropping_an_unfinished_body_stops_the_upload_without_an_error() {
    let identity = pair();
    let running = start(&identity, super::abandons_a_pending_read);
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut send, _recv) = quic.open_bi().await.expect("request stream");
    let headers = request_headers_frame(&format!("localhost:{}", running.address.port()));
    send.write_all(&headers).await.expect("request headers");
    let stopped = tokio::time::timeout(Duration::from_secs(2), send.stopped())
        .await
        .expect("upload stopped")
        .expect("connection remains open");
    assert_eq!(
        stopped.map(quinn::VarInt::into_inner),
        Some(Code::H3_NO_ERROR.value())
    );
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

fn field_section_frame(count: usize) -> Vec<u8> {
    let mut fields = vec![0x00, 0x00];
    for _ in 0..count {
        prefixed(0x20, 3, 5, &mut fields);
        fields.extend_from_slice(b"x-big");
        prefixed(0x00, 7, 0, &mut fields);
    }
    headers_frame(&fields)
}

fn headers_frame_past_the_encoded_limit() -> Vec<u8> {
    let value = vec![b'a'; (1 << 20) + 1];
    let mut fields = vec![0x00, 0x00];
    prefixed(0x20, 3, 5, &mut fields);
    fields.extend_from_slice(b"x-big");
    prefixed(0x00, 7, value.len(), &mut fields);
    fields.extend_from_slice(&value);
    headers_frame(&fields)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_header_section_is_answered_and_finished_not_reset() {
    let identity = pair();
    let running = start_with(&identity, echo, Duration::from_secs(1), |options| {
        options.header_read_timeout = Duration::from_secs(10);
    });
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut oversized, mut answer) = quic.open_bi().await.expect("oversized stream");
    oversized
        .write_all(&field_section_frame(30_000))
        .await
        .expect("oversized headers");
    let read = tokio::time::timeout(Duration::from_secs(5), answer.read_to_end(4096))
        .await
        .expect("an answer before the deadline");
    let answered = read.expect("a finished 431 response, not a reset");
    assert_eq!(running.handle.activity().rejected_heads, 1);
    assert_response(
        &identity,
        &answered,
        StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
        b"",
    )
    .await;
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_header_section_is_too_large_only_past_64_kib() {
    const FIELD_SIZE: usize = 32 + "x-big".len();
    let identity = pair();
    let running = start(&identity, echo);
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let largest = (64 << 10) / FIELD_SIZE;
    for (fields, rejected) in [(largest, 0), (largest + 1, 1)] {
        let (mut send, mut answer) = quic.open_bi().await.expect("request stream");
        send.write_all(&field_section_frame(fields))
            .await
            .expect("headers");
        let read = tokio::time::timeout(Duration::from_secs(2), answer.read_to_end(4096))
            .await
            .expect("an answer before the deadline");
        assert_eq!(
            (read.is_ok(), running.handle.activity().rejected_heads),
            (rejected == 1, rejected),
            "{fields} fields"
        );
    }
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_rejection_the_client_has_no_room_for_is_reset_instead_of_finished() {
    const CLIENT_WINDOW: u32 = 4096;
    let identity = pair();
    let running = start(&identity, async |_| {
        reply(StatusCode::OK, vec![0_u8; 64 << 10])
    });
    let mut transport = quinn::TransportConfig::default();
    transport.receive_window(CLIENT_WINDOW.into());
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let quic = raw_quic(&identity, running.address, provider, transport).await;
    let (mut filling, _unread) = quic.open_bi().await.expect("filling stream");
    let headers = request_headers_frame(&format!("localhost:{}", running.address.port()));
    filling.write_all(&headers).await.expect("request headers");
    tokio::time::timeout(Duration::from_secs(2), async {
        while quic.stats().udp_rx.bytes <= CLIENT_WINDOW.into() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the first response fills the client window");
    let (mut oversized, mut answer) = quic.open_bi().await.expect("oversized stream");
    oversized
        .write_all(&field_section_frame(30_000))
        .await
        .expect("oversized headers");
    let read = tokio::time::timeout(Duration::from_secs(5), answer.read_to_end(4096))
        .await
        .expect("an answer before the deadline");
    assert_matches!(
        read,
        Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(code)))
            if code.into_inner() == Code::H3_REQUEST_REJECTED.value()
    );
    quic.close(0_u8.into(), b"");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

struct Silent {
    _held: oneshot::Sender<()>,
}

impl Body for Silent {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Pending
    }
}

#[tokio::test]
async fn a_lost_connection_releases_a_response_with_nothing_to_send() {
    let identity = pair();
    let (held, released) = oneshot::channel();
    let held = Mutex::new(Some(held));
    let running = start(&identity, move |_| {
        let held = held.lock().expect("held").take().expect("one request");
        async move { http::Response::new(Silent { _held: held }) }
    });
    let (mut sender, quic, driving) = raw_client(&identity, running.address).await;
    let mut stream = sender
        .send_request(post_head(running.address, "/silent"))
        .await
        .expect("request");
    let response = stream.recv_response().await.expect("response head");
    assert_eq!(response.status(), StatusCode::OK);
    quic.close(0_u8.into(), b"");
    let dropped = tokio::time::timeout(Duration::from_secs(1), released)
        .await
        .expect("the body is released with its connection");
    assert!(dropped.is_err());
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_headers_frame_past_the_encoded_limit_closes_the_connection_before_decoding() {
    let identity = pair();
    let running = start_with(&identity, echo, Duration::from_secs(1), |options| {
        options.header_read_timeout = Duration::from_secs(10);
    });
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut oversized, _answer) = quic.open_bi().await.expect("oversized stream");
    let _ = oversized
        .write_all(&headers_frame_past_the_encoded_limit())
        .await;
    let closed = tokio::time::timeout(Duration::from_secs(5), quic.closed())
        .await
        .expect("the connection closes before the deadline");
    assert!(
        matches!(
            &closed,
            quinn::ConnectionError::ApplicationClosed(close)
                if close.error_code.into_inner() == Code::H3_EXCESSIVE_LOAD.value()
        ),
        "{closed:?}"
    );
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}
