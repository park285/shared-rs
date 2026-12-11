mod abandoned;
mod admission;
mod drain_relay;
mod remote;
mod response_head;
mod streaming;

use std::future::poll_fn;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use http::HeaderValue;
use http::header::CONTENT_LENGTH;
use http_body_util::{Empty, Full};
use quinn::crypto::rustls::QuicClientConfig;

use bytes::Bytes;
use http::StatusCode;
use http_body::Body;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use super::{Drained, RequestBody, Server, ServerOptions};
use crate::testing::{Files, Pair, client, files, only, pair, pair_for, read_all};
use crate::{
    Error, Kind, QuicSettings, client_config, parse_pinned_trust_anchors, parse_trust_anchors,
};

struct Running {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<Drained>,
    files: Files,
    _directory: tempfile::TempDir,
}

fn options(directory: &std::path::Path) -> ServerOptions {
    let paths = files(directory);
    ServerOptions {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        cert_file: paths.cert,
        key_file: paths.key,
        reload_interval: Duration::from_millis(100),
        header_read_timeout: Duration::from_millis(200),
        body_read_timeout: Some(Duration::from_millis(200)),
        max_connections: None,
    }
}

fn start<F, R, B>(identity: &Pair, handler: F) -> Running
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<B>> + Send + 'static,
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    start_draining(identity, handler, Duration::from_secs(1))
}

fn start_draining<F, R, B>(identity: &Pair, handler: F, drain_timeout: Duration) -> Running
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<B>> + Send + 'static,
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    start_with(identity, handler, drain_timeout, |_| {})
}

fn start_with<F, R, B>(
    identity: &Pair,
    handler: F,
    drain_timeout: Duration,
    adjust: impl FnOnce(&mut ServerOptions),
) -> Running
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<B>> + Send + 'static,
    B: Body<Data = Bytes> + Send + Unpin + 'static,
{
    let directory = tempfile::tempdir().expect("tempdir");
    files(directory.path()).write(&identity.certificate, &identity.key);
    let mut configured = options(directory.path());
    adjust(&mut configured);
    let server = Server::bind(&configured).expect("bind");
    let address = server.local_addr().expect("address");
    let (stop, stopped) = oneshot::channel();
    let serving = tokio::spawn(server.serve(handler, async move {
        let _ = stopped.await;
        tokio::time::Instant::now() + drain_timeout
    }));
    Running {
        address,
        stop,
        serving,
        files: files(directory.path()),
        _directory: directory,
    }
}

async fn collect(body: RequestBody) -> Result<Vec<u8>, Error> {
    let mut body = pin!(body);
    let mut bytes = Vec::new();
    while let Some(frame) = poll_fn(|context| body.as_mut().poll_frame(context)).await {
        if let Ok(data) = frame?.into_data() {
            bytes.extend_from_slice(&data);
        }
    }
    Ok(bytes)
}

fn reply(status: StatusCode, body: impl Into<Bytes>) -> http::Response<Full<Bytes>> {
    let mut response = http::Response::new(Full::new(body.into()));
    *response.status_mut() = status;
    response
}

async fn echo(request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    match collect(body).await {
        Ok(bytes) => reply(
            StatusCode::OK,
            format!("{} {} {}", parts.method, parts.uri.path(), bytes.len()),
        ),
        Err(error) if error.kind() == Kind::TimedOut => {
            reply(StatusCode::REQUEST_TIMEOUT, error.to_string())
        }
        Err(error) => reply(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

fn post(address: SocketAddr, path: &str) -> http::Request<Empty<Bytes>> {
    let mut request = http::Request::new(Empty::new());
    *request.method_mut() = http::Method::POST;
    *request.uri_mut() = format!("https://localhost:{}{path}", address.port())
        .parse()
        .expect("uri");
    request
}

fn post_head(address: SocketAddr, path: &str) -> http::Request<()> {
    let mut request = http::Request::new(());
    *request.method_mut() = http::Method::POST;
    *request.uri_mut() = format!("https://localhost:{}{path}", address.port())
        .parse()
        .expect("uri");
    request
}

#[tokio::test]
async fn requests_and_responses_round_trip() {
    let identity = pair();
    let running = start(&identity, echo);
    let client = client(&identity.authority, running.address);
    let request = post(running.address, "/echo").map(|_| Full::new(Bytes::from_static(b"hello")));
    let response = client.send(request).await.expect("response");
    assert_eq!(response.head.status, StatusCode::OK);
    assert_eq!(
        response.head.headers.get(CONTENT_LENGTH),
        Some(&HeaderValue::from_static("12"))
    );
    assert_eq!(read_all(response.body).await, b"POST /echo 5");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn bodiless(request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    match request.uri().path() {
        "/no-content" => reply(StatusCode::NO_CONTENT, "dropped"),
        "/not-modified" => reply(StatusCode::NOT_MODIFIED, "dropped"),
        _ => reply(StatusCode::OK, "dropped"),
    }
}

#[tokio::test]
async fn responses_that_forbid_a_body_send_none() {
    let identity = pair();
    let running = start(&identity, bodiless);
    let client = client(&identity.authority, running.address);
    let mut head = post(running.address, "/head");
    *head.method_mut() = http::Method::HEAD;
    let mut bodies = Vec::new();
    for request in [
        head,
        post(running.address, "/no-content"),
        post(running.address, "/not-modified"),
    ] {
        let response = client.send(request).await.expect("response");
        let length = response.head.headers.get(CONTENT_LENGTH).cloned();
        bodies.push((response.head.status, length, read_all(response.body).await));
    }
    assert_eq!(
        bodies,
        [
            (
                StatusCode::OK,
                Some(HeaderValue::from_static("7")),
                Vec::new()
            ),
            (StatusCode::NO_CONTENT, None, Vec::new()),
            (StatusCode::NOT_MODIFIED, None, Vec::new()),
        ]
    );
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[test]
fn zero_intervals_are_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let base = options(directory.path());
    let refused = [
        ServerOptions {
            reload_interval: Duration::ZERO,
            ..options(directory.path())
        },
        ServerOptions {
            header_read_timeout: Duration::ZERO,
            ..options(directory.path())
        },
        ServerOptions {
            body_read_timeout: Some(Duration::ZERO),
            ..base
        },
    ]
    .map(|options| Server::bind(&options).err().map(|error| error.kind()));
    assert_eq!(refused, [Some(Kind::Config); 3]);
}

#[tokio::test]
async fn reload_intervals_past_the_clock_range_are_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let options = ServerOptions {
        reload_interval: Duration::MAX,
        ..options(directory.path())
    };
    let refused = Server::bind(&options).err().map(|error| error.kind());
    assert_eq!(refused, Some(Kind::Config));
}

#[tokio::test]
async fn a_leaf_listed_as_its_own_root_is_trusted_for_an_ip_name() {
    let identity = pair_for("127.0.0.1");
    let running = start(&identity, echo);
    let anchors = parse_pinned_trust_anchors(identity.certificate.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    let client = crate::Client::new(
        config,
        crate::ClientOptions {
            host: running.address.ip().to_string(),
            port: running.address.port(),
            server_name: Some("127.0.0.1".to_owned()),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    );
    let response = client
        .send(post(running.address, "/listed"))
        .await
        .expect("response");
    assert_eq!(response.head.status, StatusCode::OK);
    assert_eq!(read_all(response.body).await, b"POST /listed 0");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

type RawSender = h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>;

async fn raw_client(
    identity: &Pair,
    address: SocketAddr,
) -> (RawSender, quinn::Connection, JoinHandle<()>) {
    raw_client_using(
        identity,
        address,
        rustls::crypto::aws_lc_rs::default_provider(),
    )
    .await
}

async fn raw_client_using(
    identity: &Pair,
    address: SocketAddr,
    provider: rustls::crypto::CryptoProvider,
) -> (RawSender, quinn::Connection, JoinHandle<()>) {
    let quic = raw_quic(
        identity,
        address,
        provider,
        quinn::TransportConfig::default(),
    )
    .await;
    let (mut driver, sender) = h3::client::new(h3_quinn::Connection::new(quic.clone()))
        .await
        .expect("h3");
    let driving = tokio::spawn(async move {
        let _ = poll_fn(|context| driver.poll_close(context)).await;
    });
    (sender, quic, driving)
}

async fn raw_quic(
    identity: &Pair,
    address: SocketAddr,
    provider: rustls::crypto::CryptoProvider,
    transport: quinn::TransportConfig,
) -> quinn::Connection {
    let anchors = parse_trust_anchors(identity.authority.as_bytes()).expect("anchors");
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(Arc::clone(anchors.store()))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut config = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(tls).expect("QUIC client config"),
    ));
    config.transport_config(Arc::new(transport));
    let endpoint =
        quinn::Endpoint::client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("endpoint");
    endpoint
        .connect_with(config, address, "localhost")
        .expect("connect")
        .await
        .expect("handshake")
}

async fn stalled_upload(identity: &Pair, address: SocketAddr) -> (StatusCode, Duration) {
    let (mut sender, _quic, driving) = raw_client(identity, address).await;
    let mut request = post_head(address, "/stall");
    request
        .headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
    let started = Instant::now();
    let mut stream = sender.send_request(request).await.expect("request");
    stream
        .send_data(Bytes::from_static(b"abc"))
        .await
        .expect("partial body");
    let response = stream.recv_response().await.expect("response");
    driving.abort();
    (response.status(), started.elapsed())
}

#[tokio::test]
async fn stalled_request_bodies_time_out() {
    let identity = pair();
    let running = start(&identity, echo);
    let (status, elapsed) = stalled_upload(&identity, running.address).await;
    assert_eq!(status, StatusCode::REQUEST_TIMEOUT);
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn shutdown_finishes_in_flight_requests_and_refuses_new_ones() {
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (on_enter, on_release) = (Arc::clone(&entered), Arc::clone(&release));
    let running = start(&identity, move |_request| {
        let (entered, release) = (Arc::clone(&on_enter), Arc::clone(&on_release));
        async move {
            entered.notify_one();
            release.notified().await;
            reply(StatusCode::OK, "done")
        }
    });
    let address = running.address;
    let first = client(&identity.authority, address);
    let in_flight = tokio::spawn(async move {
        let response = first.send(post(address, "/slow")).await.expect("response");
        (response.head.status, read_all(response.body).await)
    });
    entered.notified().await;
    let _ = running.stop.send(());
    tokio::time::sleep(Duration::from_millis(100)).await;
    release.notify_one();
    let (status, body) = in_flight.await.expect("in flight");
    let refused_at = Instant::now();
    let late = client(&identity.authority, address)
        .send(post(address, "/late"))
        .await;
    assert!(late.is_err());
    assert!(
        refused_at.elapsed() < Duration::from_secs(1),
        "{:?}",
        refused_at.elapsed()
    );
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"done".as_slice())
    );
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn closing_a_client_ends_the_connection_a_response_still_holds() {
    let identity = pair();
    let running = start(&identity, echo);
    let address = running.address;
    let held = client(&identity.authority, address);
    let response = held.send(post(address, "/held")).await.expect("response");
    held.close().await;
    let started = Instant::now();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
    let elapsed = started.elapsed();
    drop(response);
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
}

#[tokio::test]
async fn shutdown_does_not_wait_for_an_idle_client_to_close() {
    let identity = pair();
    let running = start_draining(&identity, echo, Duration::from_secs(10));
    let address = running.address;
    let idle = client(&identity.authority, address);
    let response = idle.send(post(address, "/idle")).await.expect("response");
    assert_eq!(read_all(response.body).await, b"POST /idle 0");
    let started = Instant::now();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
    let elapsed = started.elapsed();
    drop(idle);
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
}

#[tokio::test]
async fn new_connections_use_a_reloaded_certificate() {
    let first = pair();
    let second = pair();
    let running = start(&first, echo);
    let address = running.address;
    let ping = |authority: String| async move {
        client(&authority, address)
            .send(post(address, "/ping"))
            .await
            .map(|response| response.head.status)
    };
    assert_eq!(
        ping(first.authority.clone()).await.expect("first"),
        StatusCode::OK
    );
    running.files.write(&second.certificate, &second.key);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        ping(second.authority.clone()).await.expect("second"),
        StatusCode::OK
    );
    assert!(ping(first.authority.clone()).await.is_err());
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn early(_request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    reply(StatusCode::OK, "early")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_response_survives_the_server_ending_the_request_early() {
    let identity = pair();
    let running = start(&identity, early);
    let client = client(&identity.authority, running.address);
    let payload = Bytes::from(vec![b'x'; 256 * 16 * 1024]);
    for _ in 0..20 {
        let request = post(running.address, "/early").map(|_| Full::new(payload.clone()));
        let response = client.send(request).await.expect("response");
        assert_eq!(response.head.status, StatusCode::OK);
        assert_eq!(read_all(response.body).await, b"early");
    }
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn held_after_timeout(request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    let mut body = pin!(request.into_body());
    let mut timed_out = false;
    while let Some(frame) = poll_fn(|context| body.as_mut().poll_frame(context)).await {
        if let Err(error) = frame {
            timed_out = error.kind() == Kind::TimedOut;
            break;
        }
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    reply(
        if timed_out {
            StatusCode::REQUEST_TIMEOUT
        } else {
            StatusCode::OK
        },
        "",
    )
}

#[tokio::test]
async fn a_timed_out_request_body_is_stopped_while_the_handler_runs() {
    let identity = pair();
    let running = start(&identity, held_after_timeout);
    let (mut sender, _quic, driving) = raw_client(&identity, running.address).await;
    let mut request = post_head(running.address, "/held");
    request
        .headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
    let mut stream = sender.send_request(request).await.expect("request");
    stream
        .send_data(Bytes::from_static(b"abc"))
        .await
        .expect("partial body");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let late = stream.send_data(Bytes::from_static(b"defg")).await;
    assert!(late.is_err(), "the server did not stop the timed out body");
    let response = stream.recv_response().await.expect("response");
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_drain_deadline_forces_open_requests_closed_and_counts_them() {
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let running = start_draining(
        &identity,
        move |_request| {
            let entered = Arc::clone(&on_enter);
            async move {
                entered.notify_one();
                std::future::pending::<http::Response<Full<Bytes>>>().await
            }
        },
        Duration::from_millis(300),
    );
    let address = running.address;
    let stuck = client(&identity.authority, address);
    let waiting = tokio::spawn(async move {
        stuck
            .send(post(address, "/stuck"))
            .await
            .err()
            .map(|error| error.kind())
    });
    entered.notified().await;
    let started = Instant::now();
    let _ = running.stop.send(());
    let drained = running.serving.await.expect("serve");
    let elapsed = started.elapsed();
    assert_eq!(
        drained,
        Drained::Forced {
            requests: 1,
            deliveries: 0
        }
    );
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
    assert!(elapsed < Duration::from_millis(600), "{elapsed:?}");
    assert_eq!(waiting.await.expect("waiting client"), Some(Kind::Failed));
}

#[tokio::test]
async fn a_reset_request_body_reaches_the_handler_as_a_failure() {
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let running = start(&identity, move |request| {
        let entered = Arc::clone(&on_enter);
        async move {
            entered.notify_one();
            echo(request).await
        }
    });
    let (mut sender, _quic, driving) = raw_client(&identity, running.address).await;
    let mut request = post_head(running.address, "/reset");
    request
        .headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
    let mut stream = sender.send_request(request).await.expect("request");
    stream
        .send_data(Bytes::from_static(b"abc"))
        .await
        .expect("partial body");
    entered.notified().await;
    stream.stop_stream(h3::error::Code::H3_REQUEST_CANCELLED);
    let response = stream.recv_response().await.expect("response");
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

async fn abandons_a_pending_read(
    request: http::Request<RequestBody>,
) -> http::Response<Full<Bytes>> {
    let mut body = Box::pin(request.into_body());
    let pending =
        poll_fn(|context| std::task::Poll::Ready(body.as_mut().poll_frame(context).is_pending()))
            .await;
    drop(body);
    reply(
        if pending {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        },
        "",
    )
}

#[tokio::test]
async fn dropping_a_body_with_a_pending_read_still_answers() {
    let identity = pair();
    let running = start(&identity, abandons_a_pending_read);
    let (mut sender, _quic, driving) = raw_client(&identity, running.address).await;
    let mut request = post_head(running.address, "/abandon");
    request
        .headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
    let mut stream = sender.send_request(request).await.expect("request");
    let response = tokio::time::timeout(Duration::from_secs(2), stream.recv_response())
        .await
        .expect("answered")
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn an_untrusted_server_fails_with_the_quic_error_as_its_source() {
    let identity = pair();
    let stranger = pair();
    let running = start(&identity, echo);
    let error = client(&stranger.authority, running.address)
        .send(post(running.address, "/untrusted"))
        .await
        .expect_err("untrusted handshake");
    let source = std::error::Error::source(&error).expect("source");
    assert!(
        source.downcast_ref::<quinn::ConnectionError>().is_some(),
        "{source:?}"
    );
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn post_quantum_only_and_classical_only_clients_complete_requests() {
    let identity = pair();
    let running = start(&identity, echo);
    for group in [
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
    ] {
        let (mut sender, quic, driving) =
            raw_client_using(&identity, running.address, only(group)).await;
        let mut stream = sender
            .send_request(post_head(running.address, "/kx"))
            .await
            .expect("request");
        stream.finish().await.expect("finish");
        let response = stream.recv_response().await.expect("response");
        assert_eq!(response.status(), StatusCode::OK, "{:?}", group.name());
        quic.close(0_u32.into(), b"done");
        driving.abort();
    }
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

fn request_headers_frame(authority: &str) -> Vec<u8> {
    let mut block = vec![0x00, 0x00, 0xD4, 0xD7, 0xC1, 0x50];
    block.push(u8::try_from(authority.len()).expect("short authority"));
    block.extend_from_slice(authority.as_bytes());
    let mut frame = vec![0x01, u8::try_from(block.len()).expect("short header block")];
    frame.extend_from_slice(&block);
    frame
}

#[tokio::test]
async fn a_data_frame_cut_short_by_fin_closes_the_connection_with_frame_error() {
    let identity = pair();
    let running = start(&identity, echo);
    let quic = raw_quic(
        &identity,
        running.address,
        rustls::crypto::aws_lc_rs::default_provider(),
        quinn::TransportConfig::default(),
    )
    .await;
    let (mut send, mut recv) = quic.open_bi().await.expect("bidirectional stream");
    let mut wire = request_headers_frame(&format!("localhost:{}", running.address.port()));
    wire.extend_from_slice(&[0x00, 0x16]);
    send.write_all(&wire).await.expect("write");
    send.finish().expect("finish");
    let outcome = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(64 * 1024))
        .await
        .expect("the server answers the truncated frame");
    let frame_error = quinn::VarInt::from_u32(0x106);
    assert!(
        matches!(
            &outcome,
            Err(quinn::ReadToEndError::Read(quinn::ReadError::ConnectionLost(
                quinn::ConnectionError::ApplicationClosed(close)
            ))) if close.error_code == frame_error
        ),
        "{outcome:?}"
    );
    let (mut sender, _quic, driving) = raw_client(&identity, running.address).await;
    let mut stream = sender
        .send_request(post_head(running.address, "/after"))
        .await
        .expect("request");
    stream.finish().await.expect("finish");
    let status = stream.recv_response().await.expect("response").status();
    driving.abort();
    assert_eq!(status, StatusCode::OK);
}
