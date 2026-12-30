use std::time::{Duration, Instant};

use bytes::Bytes;
use http::StatusCode;
use http_body_util::{BodyExt, Full};

use super::{RequestBody, Running, Server, options, post, reply, run};
use crate::testing::{Pair, client, files, pair, read_all};
use crate::{Error, RecvBody};

const STALL: Duration = Duration::from_millis(400);
const LARGE: usize = 8 << 20;

async fn sized(request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    let length = if request.uri().path() == "/large" {
        LARGE
    } else {
        2
    };
    reply(StatusCode::OK, vec![b'x'; length])
}

fn stalling(identity: &Pair, write_timeout: Option<Duration>) -> Running {
    let directory = tempfile::tempdir().expect("tempdir");
    files(directory.path()).write(&identity.certificate, &identity.key);
    let mut options = options(directory.path());
    options.write_timeout = write_timeout;
    let mut server = Server::bind(&options).expect("bind");
    server.timeouts.write_stall = STALL;
    run(directory, server, sized, Duration::from_secs(1))
}

async fn read_slowly(body: &mut RecvBody) -> Result<usize, Error> {
    let mut received = 0;
    let mut paused_at = 0;
    while let Some(frame) = body.frame().await {
        received += frame?.data_ref().map_or(0, Bytes::len);
        if received - paused_at >= LARGE / 16 {
            paused_at = received;
            tokio::time::sleep(STALL / 5).await;
        }
    }
    Ok(received)
}

#[tokio::test]
async fn a_response_nobody_reads_is_reset_without_closing_the_connection() {
    let identity = pair();
    let running = stalling(&identity, None);
    let client = client(&identity.authority, running.address);
    let mut unread = client
        .send(post(running.address, "/large"))
        .await
        .expect("response");
    tokio::time::sleep(STALL * 3).await;
    let mut received = 0;
    let failure = loop {
        match unread.body.frame().await {
            Some(Ok(frame)) => received += frame.data_ref().map_or(0, Bytes::len),
            Some(Err(error)) => break Some(error),
            None => break None,
        }
    };
    assert!(
        failure.is_some(),
        "{received} bytes arrived after the stall"
    );
    assert!(received < LARGE);
    assert_eq!(running.handle.activity().timed_out_writes, 1);
    let next = client
        .send(post(running.address, "/small"))
        .await
        .expect("the connection still serves requests");
    assert_eq!(read_all(next.body).await, b"xx");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_slow_reader_that_keeps_reading_gets_the_whole_response() {
    let identity = pair();
    let running = stalling(&identity, None);
    let client = client(&identity.authority, running.address);
    let started = Instant::now();
    let mut response = client
        .send(post(running.address, "/large"))
        .await
        .expect("response");
    let received = read_slowly(&mut response.body).await;
    assert_eq!(received.expect("whole response"), LARGE);
    assert!(started.elapsed() > STALL * 2);
    assert_eq!(running.handle.activity().timed_out_writes, 0);
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_write_timeout_ends_a_response_that_is_read_too_slowly() {
    let identity = pair();
    let running = stalling(&identity, Some(STALL));
    let client = client(&identity.authority, running.address);
    let mut slow = client
        .send(post(running.address, "/large"))
        .await
        .expect("response");
    assert!(read_slowly(&mut slow.body).await.is_err());
    assert_eq!(running.handle.activity().timed_out_writes, 1);
    let next = client
        .send(post(running.address, "/small"))
        .await
        .expect("the connection still serves requests");
    assert_eq!(read_all(next.body).await, b"xx");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}
