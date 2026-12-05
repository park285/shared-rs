use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use http::StatusCode;
use tokio::sync::Notify;

use super::{echo, post, raw_client, reply, start_draining, start_with};
use crate::Kind;
use crate::server::Drained;
use crate::testing::{client, pair};

async fn late_request(quic: &quinn::Connection) -> Result<Option<usize>, quinn::ReadError> {
    let (mut late, mut late_body) = quic.open_bi().await.expect("late stream");
    late.write_all(&[0x01, 0x00]).await.expect("late write");
    let mut buffer = [0_u8; 16];
    tokio::time::timeout(Duration::from_secs(2), late_body.read(&mut buffer))
        .await
        .expect("rejection before the deadline")
}

#[tokio::test]
async fn requests_after_goaway_are_rejected_without_holding_shutdown() {
    let identity = pair();
    let release = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let (on_release, on_enter) = (Arc::clone(&release), Arc::clone(&entered));
    let running = start_draining(
        &identity,
        move |_request| {
            let (release, entered) = (Arc::clone(&on_release), Arc::clone(&on_enter));
            async move {
                entered.notify_one();
                release.notified().await;
                reply(StatusCode::OK, "held")
            }
        },
        Duration::from_secs(5),
    );
    let (mut sender, quic, driving) = raw_client(&identity, running.address).await;
    let mut held = sender
        .send_request(post(running.address, "/held"))
        .await
        .expect("request");
    held.finish().await.expect("finish request");
    entered.notified().await;
    let started = Instant::now();
    let _ = running.stop.send(());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let rejected = late_request(&quic).await;
    assert!(
        matches!(
            rejected,
            Err(quinn::ReadError::Reset(code))
                if code.into_inner() == h3::error::Code::H3_REQUEST_REJECTED.value()
        ),
        "{rejected:?}"
    );
    release.notify_one();
    let response = held.recv_response().await.expect("held response");
    assert_eq!(response.status(), StatusCode::OK);
    while held.recv_data().await.expect("held body").is_some() {}
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    driving.abort();
}

#[tokio::test]
async fn a_stream_that_never_sends_headers_does_not_hold_shutdown() {
    let identity = pair();
    let running = start_draining(&identity, echo, Duration::from_secs(5));
    let (_sender, quic, driving) = raw_client(&identity, running.address).await;
    let (mut headless, _response) = quic.open_bi().await.expect("headless stream");
    headless.write_all(&[0x01]).await.expect("partial frame");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let started = Instant::now();
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    driving.abort();
}

async fn first_success(client: &crate::Client, request: &http::Request<()>) -> StatusCode {
    loop {
        if let Ok(response) = client.send(request, &[]).await {
            return response.head.status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn connections_beyond_the_limit_are_refused_until_one_closes() {
    let identity = pair();
    let limit = NonZeroUsize::new(1);
    let running = start_with(&identity, echo, Duration::from_secs(1), limit);
    let first = client(&identity.authority, running.address);
    let request = post(running.address, "/first");
    let answered = first.send(&request, &[]).await.expect("first connection");
    assert_eq!(answered.head.status, StatusCode::OK);
    let second = client(&identity.authority, running.address);
    let refused = second.send(&request, &[]).await.err();
    assert_eq!(refused.map(|error| error.kind()), Some(Kind::Failed));
    first.close().await;
    let third = client(&identity.authority, running.address);
    let reopened = tokio::time::timeout(Duration::from_secs(2), first_success(&third, &request))
        .await
        .expect("a slot frees after the first client closes");
    assert_eq!(reopened, StatusCode::OK);
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}
