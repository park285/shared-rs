use std::sync::Arc;
use std::time::Duration;

use h3::error::{Code, StreamError};
use http::StatusCode;
use tokio::sync::Notify;

use super::{RequestBody, echo, post_head, raw_client, reply, start, start_with};
use crate::testing::pair;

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

fn headers_frame(fields: &[u8]) -> Vec<u8> {
    let length = u32::try_from(fields.len()).expect("frame length") | 0x8000_0000;
    let mut frame = vec![0x01];
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(fields);
    frame
}

fn oversized_field_section_frame() -> Vec<u8> {
    let mut fields = vec![0x00, 0x00];
    for _ in 0..30_000 {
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
        .write_all(&oversized_field_section_frame())
        .await
        .expect("oversized headers");
    let read = tokio::time::timeout(Duration::from_secs(5), answer.read_to_end(4096))
        .await
        .expect("an answer before the deadline");
    let answered = read.expect("a finished 431 response, not a reset");
    assert_eq!(answered.first(), Some(&0x01), "{answered:?}");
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
