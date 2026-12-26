use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::CONTENT_LENGTH;
use http::{HeaderMap, HeaderValue, StatusCode};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;
use tokio::sync::mpsc;

use super::{Drained, RequestBody, post, start};
use crate::testing::{accept, client, pair, pair_for, server_endpoint};
use crate::{Client, ClientOptions, Kind, QuicSettings, TrustAnchors, client_config};

type BodyStep = Result<Frame<Bytes>, io::Error>;

struct ScriptedBody {
    steps: VecDeque<BodyStep>,
}

impl Body for ScriptedBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<BodyStep>> {
        Poll::Ready(self.get_mut().steps.pop_front())
    }
}

struct ChannelBody {
    rx: mpsc::UnboundedReceiver<BodyStep>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<BodyStep>> {
        self.get_mut().rx.poll_recv(context)
    }
}

#[tokio::test]
async fn mid_stream_body_error_resets_response_instead_of_finishing() {
    let identity = pair();
    let (tx, rx) = mpsc::unbounded_channel();
    let tx_cell = Arc::new(std::sync::Mutex::new(Some(rx)));
    let running = start(&identity, move |_request| {
        let rx = tx_cell.lock().expect("rx").take().expect("once");
        async move { http::Response::new(ChannelBody { rx }) }
    });
    tx.send(Ok(Frame::data(Bytes::from_static(b"partial-"))))
        .expect("chunk");
    let client = client(&identity.authority, running.address);
    let mut response = client
        .send(post(running.address, "/fail-mid-stream"))
        .await
        .expect("response head");
    let first = response.body.next().await.expect("first chunk");
    assert_eq!(first, Some(Bytes::from_static(b"partial-")));
    tx.send(Err(io::Error::other("mid-stream failure")))
        .expect("error");
    let second = response.body.next().await.expect_err("stream reset error");
    assert_eq!(second.kind(), Kind::Failed);
    drop(response);
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

async fn collect_with_trailer(
    mut body: crate::RecvBody,
    trailer_name: &str,
) -> (Vec<u8>, Option<HeaderValue>) {
    let mut data = Vec::new();
    let mut seen_trailer = None;
    while let Some(frame) = BodyExt::frame(&mut body).await {
        let frame = frame.expect("frame");
        let frame = match frame.into_data() {
            Ok(chunk) => {
                data.extend_from_slice(&chunk);
                continue;
            }
            Err(frame) => frame,
        };
        if let Ok(trailers) = frame.into_trailers() {
            seen_trailer = trailers.get(trailer_name).cloned();
        }
    }
    (data, seen_trailer)
}

#[tokio::test]
async fn streaming_response_sends_chunks_and_trailers_without_content_length() {
    let identity = pair();
    let running = start(&identity, |_request| async {
        let mut trailers = HeaderMap::new();
        trailers.insert("x-trailer", HeaderValue::from_static("ok"));
        let mut steps = VecDeque::new();
        steps.push_back(Ok(Frame::data(Bytes::from_static(b"hello "))));
        steps.push_back(Ok(Frame::data(Bytes::from_static(b"world"))));
        steps.push_back(Ok(Frame::trailers(trailers)));
        http::Response::new(ScriptedBody { steps })
    });
    let client = client(&identity.authority, running.address);
    let response = client
        .send(post(running.address, "/stream"))
        .await
        .expect("response head");
    assert_eq!(response.head.status, StatusCode::OK);
    assert!(response.head.headers.get(CONTENT_LENGTH).is_none());
    let (data, seen_trailer) = collect_with_trailer(response.body, "x-trailer").await;
    assert_eq!(data, b"hello world");
    assert_eq!(seen_trailer, Some(HeaderValue::from_static("ok")));
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

async fn full_duplex_echo(request: http::Request<RequestBody>) -> http::Response<ChannelBody> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut body = request.into_body();
    tokio::spawn(async move {
        let _ = tx.send(Ok(Frame::data(Bytes::from_static(b"head-ready;"))));
        while let Some(frame) = BodyExt::frame(&mut body).await {
            let Ok(frame) = frame else {
                let _ = tx.send(Err(io::Error::other("request read failed")));
                return;
            };
            let _ = tx.send(Ok(frame));
        }
    });
    http::Response::new(ChannelBody { rx })
}

#[tokio::test]
async fn ready_upload_runs_on_the_sending_task() {
    let identity = pair();
    let running = start(&identity, super::echo);
    let client = client(&identity.authority, running.address);
    let sending = tokio::task::try_id();
    let body = http_body_util::Full::new(Bytes::from_static(b"ready")).map_frame(move |frame| {
        assert_eq!(tokio::task::try_id(), sending);
        frame
    });
    let request = post(running.address, "/ready").map(|_| body);
    let response = client.send(request).await.expect("response");
    assert_eq!(response.head.status, StatusCode::OK);
    let _ = response.body.collect().await.expect("body");
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn immediately_ready_empty_frames_yield_before_the_upload_finishes() {
    let identity = pair();
    let running = start(&identity, super::echo);
    let client = client(&identity.authority, running.address);
    let streaming = Arc::new(AtomicBool::new(false));
    let observing = Arc::clone(&streaming);
    let mut steps: VecDeque<_> = (0..1024).map(|_| Ok(Frame::data(Bytes::new()))).collect();
    steps.push_back(Ok(Frame::data(Bytes::from_static(b"end"))));
    let body = ScriptedBody { steps }.map_frame(move |frame| {
        streaming.store(
            frame.data_ref().is_some_and(Bytes::is_empty),
            Ordering::Release,
        );
        frame
    });
    let request = post(running.address, "/ready-frames").map(|_| body);
    let response = tokio::spawn(async move {
        let mut send = std::pin::pin!(client.send(request));
        let mut yielded = false;
        let result = std::future::poll_fn(|context| {
            let state = send.as_mut().poll(context);
            yielded |= state.is_pending() && observing.load(Ordering::Acquire);
            state
        })
        .await;
        assert!(yielded);
        result
    })
    .await
    .expect("send task")
    .expect("response");
    assert_eq!(response.head.status, StatusCode::OK);
    let _ = response.body.collect().await.expect("body");
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn immediately_ready_empty_response_frames_yield_before_the_payload() {
    let identity = pair();
    let started = Arc::new(tokio::sync::Notify::new());
    let progressed = Arc::new(AtomicBool::new(false));
    let observer = tokio::spawn({
        let started = Arc::clone(&started);
        let progressed = Arc::clone(&progressed);
        async move {
            started.notified().await;
            progressed.store(true, Ordering::Release);
        }
    });
    let running = start(&identity, move |_| {
        let started = Arc::clone(&started);
        let progressed = Arc::clone(&progressed);
        let mut steps: VecDeque<_> = (0..1024).map(|_| Ok(Frame::data(Bytes::new()))).collect();
        steps.push_back(Ok(Frame::data(Bytes::from_static(b"end"))));
        let body = ScriptedBody { steps }.map_frame(move |frame| {
            if frame.data_ref().is_some_and(Bytes::is_empty) {
                started.notify_one();
            } else {
                assert!(progressed.load(Ordering::Acquire));
            }
            frame
        });
        std::future::ready(http::Response::new(body))
    });
    let client = client(&identity.authority, running.address);
    let response = client
        .send(post(running.address, "/empty-frames"))
        .await
        .expect("response");
    assert_eq!(crate::testing::read_all(response.body).await, b"end");
    observer.await.expect("observer");
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn rejection_after_the_first_upload_chunk_drops_the_producer_without_replay() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let client = client(&identity.authority, address);
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(Ok(Frame::data(Bytes::from_static(b"partial"))))
        .expect("first chunk");
    let request = post(address, "/upload").map(|_| ChannelBody { rx });
    let reject = async {
        let (quic, mut server) = accept(&endpoint).await.expect("connection");
        let resolver = server.accept().await.expect("accept").expect("request");
        let (_, mut stream) = resolver.resolve_request().await.expect("headers");
        stream
            .recv_data()
            .await
            .expect("read")
            .expect("first chunk");
        stream.stop_stream(h3::error::Code::H3_REQUEST_REJECTED);
        (quic, server, stream)
    };
    let exchange = std::pin::pin!(async { tokio::join!(client.send(request), reject) });
    let (response, _peer) = tokio::time::timeout(Duration::from_secs(3), exchange)
        .await
        .expect("no second connection needed");
    assert_eq!(response.unwrap_err().kind(), Kind::Unprocessed);
    assert!(tx.is_closed());
}

struct FailingUpload {
    failed: Arc<AtomicBool>,
}

impl Body for FailingUpload {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<BodyStep>> {
        while tokio::task::coop::has_budget_remaining() {
            std::task::ready!(tokio::task::coop::poll_proceed(context)).made_progress();
        }
        self.failed.store(true, Ordering::Release);
        Poll::Ready(Some(Err(io::Error::other("read failed"))))
    }
}

#[tokio::test]
async fn an_upload_error_before_the_head_stops_the_exchange_without_yielding() {
    let identity = pair();
    let running = start(&identity, super::echo);
    let client = client(&identity.authority, running.address);
    let failed = Arc::new(AtomicBool::new(false));
    let request = post(running.address, "/upload-error").map(|_| FailingUpload {
        failed: Arc::clone(&failed),
    });
    let error = tokio::spawn(async move {
        let mut send = std::pin::pin!(client.send(request));
        std::future::poll_fn(|context| {
            let result = send.as_mut().poll(context);
            assert!(!failed.load(Ordering::Acquire) || matches!(result, Poll::Ready(Err(_))));
            result
        })
        .await
    })
    .await
    .expect("send task")
    .expect_err("body failure");
    assert_eq!(error.kind(), Kind::Failed);
    assert!(error.to_string().contains("read h3 request body"));
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

fn observe_upload(
    mut body: RequestBody,
    seen: mpsc::UnboundedSender<Bytes>,
) -> http::Response<ChannelBody> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(Ok(frame)) = body.frame().await {
            if let Ok(data) = frame.into_data() {
                let _ = seen.send(data);
            }
        }
        drop(tx);
    });
    http::Response::new(ChannelBody { rx })
}

#[tokio::test]
async fn cancelling_before_response_headers_drops_the_upload() {
    let identity = pair();
    let (started, mut seen) = mpsc::unbounded_channel();
    let running = super::start_with(
        &identity,
        move |request| {
            started.send(()).expect("observer");
            super::echo(request)
        },
        Duration::from_secs(2),
        |options| options.body_read_timeout = None,
    );
    let client = client(&identity.authority, running.address);
    let (tx, rx) = mpsc::unbounded_channel();
    let request = post(running.address, "/cancel").map(|_| ChannelBody { rx });
    let mut send = Box::pin(client.send(request));
    tokio::select! {
        observed = seen.recv() => observed.expect("request head"),
        result = &mut send => panic!("unexpected result: {result:?}"),
        () = tokio::time::sleep(Duration::from_secs(3)) => panic!("request never arrived"),
    }
    drop(send);
    tokio::time::timeout(Duration::from_secs(3), tx.closed())
        .await
        .expect("cancellation must drop the upload");
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn unread_response_keeps_the_upload_running_until_it_is_dropped() {
    let identity = pair();
    let (seen, mut received) = mpsc::unbounded_channel();
    let running = super::start_with(
        &identity,
        move |request| std::future::ready(observe_upload(request.into_body(), seen.clone())),
        Duration::from_secs(2),
        |options| options.body_read_timeout = None,
    );
    let client = client(&identity.authority, running.address);
    let (tx, rx) = mpsc::unbounded_channel();
    let request = post(running.address, "/unread").map(|_| ChannelBody { rx });
    let response = tokio::time::timeout(Duration::from_secs(3), client.send(request))
        .await
        .expect("early headers")
        .expect("response");
    let data = Bytes::from_static(b"late");
    tx.send(Ok(Frame::data(data.clone()))).expect("upload");
    let observed = tokio::time::timeout(Duration::from_secs(3), received.recv())
        .await
        .expect("upload must progress without polling the response");
    assert_eq!(observed, Some(data));
    drop(response);
    tokio::time::timeout(Duration::from_secs(3), tx.closed())
        .await
        .expect("dropping response must cancel upload");
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn client_send_drives_upload_and_response_head_concurrently() {
    let identity = pair();
    let running = start(&identity, full_duplex_echo);
    let client = client(&identity.authority, running.address);
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(Ok(Frame::data(Bytes::from_static(b"ping-"))))
        .expect("send first");
    let request = post(running.address, "/duplex").map(|_| ChannelBody { rx });
    let mut response = tokio::time::timeout(Duration::from_secs(3), client.send(request))
        .await
        .expect("head arrived before upload finished")
        .expect("response");
    let head_marker = response.body.next().await.expect("head marker");
    assert_eq!(head_marker, Some(Bytes::from_static(b"head-ready;")));
    tx.send(Ok(Frame::data(Bytes::from_static(b"pong"))))
        .expect("send second");
    let mut req_trailers = HeaderMap::new();
    req_trailers.insert("x-req-trailer", HeaderValue::from_static("done"));
    tx.send(Ok(Frame::trailers(req_trailers)))
        .expect("send trailers");
    drop(tx);
    let (echoed, echoed_trailer) = collect_with_trailer(response.body, "x-req-trailer").await;
    assert_eq!(echoed, b"ping-pong");
    assert_eq!(echoed_trailer, Some(HeaderValue::from_static("done")));
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn webpki_trust_anchors_verify_ca_and_reject_unpinned_leaf() {
    let identity = pair_for("127.0.0.1");
    let running = start(&identity, |_req| async {
        let mut response = http::Response::new(http_body_util::Empty::<Bytes>::new());
        *response.status_mut() = StatusCode::NO_CONTENT;
        response
    });
    let mut ca_store = RootCertStore::empty();
    let ca_cert = CertificateDer::from_pem_slice(identity.authority.as_bytes()).expect("ca");
    ca_store.add(ca_cert).expect("add ca");
    let webpki_ca = TrustAnchors::WebPki(Arc::new(ca_store));
    let ca_client = Client::new(
        client_config(&webpki_ca, QuicSettings::STACK).expect("config"),
        ClientOptions {
            host: running.address.ip().to_string(),
            port: running.address.port(),
            server_name: Some("127.0.0.1".to_owned()),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    );
    let ok = ca_client
        .send(post(running.address, "/ok"))
        .await
        .expect("CA verified by WebPKI");
    assert_eq!(ok.head.status, StatusCode::NO_CONTENT);
    ca_client.close().await;

    let mut leaf_store = RootCertStore::empty();
    let leaf_cert = CertificateDer::from_pem_slice(identity.certificate.as_bytes()).expect("leaf");
    leaf_store.add(leaf_cert).expect("add leaf");
    let webpki_leaf = TrustAnchors::WebPki(Arc::new(leaf_store));
    let leaf_client = Client::new(
        client_config(&webpki_leaf, QuicSettings::STACK).expect("config"),
        ClientOptions {
            host: running.address.ip().to_string(),
            port: running.address.port(),
            server_name: Some("127.0.0.1".to_owned()),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    );
    let err = leaf_client
        .send(post(running.address, "/reject"))
        .await
        .expect_err("WebPki must not pin leaf");
    assert_eq!(err.kind(), Kind::Failed);
    let _ = running.stop.send(());
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}
