use std::future::poll_fn;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use http::HeaderValue;
use http::header::CONTENT_LENGTH;
use quinn::crypto::rustls::QuicClientConfig;

use bytes::Bytes;
use http::StatusCode;
use http_body::Body;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use super::{Drained, RequestBody, Server, ServerOptions};
use crate::testing::{Files, Pair, client, client_for, files, only, pair, pair_for, read_all};
use crate::{Error, Kind, parse_roots};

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
        body_read_timeout: Some(Duration::from_millis(200)),
    }
}

fn start<F, R>(identity: &Pair, handler: F) -> Running
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<Bytes>> + Send + 'static,
{
    start_draining(identity, handler, Duration::from_secs(1))
}

fn start_draining<F, R>(identity: &Pair, handler: F, drain_timeout: Duration) -> Running
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<Bytes>> + Send + 'static,
{
    let directory = tempfile::tempdir().expect("tempdir");
    files(directory.path()).write(&identity.certificate, &identity.key);
    let server = Server::bind(&options(directory.path())).expect("bind");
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

fn reply(status: StatusCode, body: impl Into<Bytes>) -> http::Response<Bytes> {
    let mut response = http::Response::new(body.into());
    *response.status_mut() = status;
    response
}

async fn echo(request: http::Request<RequestBody>) -> http::Response<Bytes> {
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

fn post(address: SocketAddr, path: &str) -> http::Request<()> {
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
    let body = [Bytes::from_static(b"hel"), Bytes::from_static(b"lo")];
    let response = client
        .send(&post(running.address, "/echo"), &body)
        .await
        .expect("response");
    assert_eq!(response.head.status, StatusCode::OK);
    assert_eq!(
        response.head.headers.get(CONTENT_LENGTH),
        Some(&HeaderValue::from_static("12"))
    );
    assert_eq!(read_all(response.body).await, b"POST /echo 5");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn bodiless(request: http::Request<RequestBody>) -> http::Response<Bytes> {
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
        let response = client.send(&request, &[]).await.expect("response");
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
            body_read_timeout: Some(Duration::ZERO),
            ..base
        },
    ]
    .map(|options| Server::bind(&options).err().map(|error| error.kind()));
    assert_eq!(refused, [Some(Kind::Config), Some(Kind::Config)]);
}

#[tokio::test]
async fn a_leaf_listed_as_its_own_root_is_trusted_for_an_ip_name() {
    let identity = pair_for("127.0.0.1");
    let running = start(&identity, echo);
    let client = client_for(&identity.certificate, running.address, "127.0.0.1");
    let response = client
        .send(&post(running.address, "/listed"), &[])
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
    let roots = parse_roots(identity.authority.as_bytes()).expect("roots");
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(Arc::clone(&roots.store))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(tls).expect("QUIC client config"),
    ));
    let endpoint =
        quinn::Endpoint::client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("endpoint");
    let quic = endpoint
        .connect_with(config, address, "localhost")
        .expect("connect")
        .await
        .expect("handshake");
    let (mut driver, sender) = h3::client::new(h3_quinn::Connection::new(quic.clone()))
        .await
        .expect("h3");
    let driving = tokio::spawn(async move {
        let _ = poll_fn(|context| driver.poll_close(context)).await;
    });
    (sender, quic, driving)
}

async fn stalled_upload(identity: &Pair, address: SocketAddr) -> (StatusCode, Duration) {
    let (mut sender, _quic, driving) = raw_client(identity, address).await;
    let mut request = post(address, "/stall");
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
        let response = first
            .send(&post(address, "/slow"), &[])
            .await
            .expect("response");
        (response.head.status, read_all(response.body).await)
    });
    entered.notified().await;
    let _ = running.stop.send(());
    tokio::time::sleep(Duration::from_millis(100)).await;
    release.notify_one();
    let (status, body) = in_flight.await.expect("in flight");
    let refused_at = Instant::now();
    let late = client(&identity.authority, address)
        .send(&post(address, "/late"), &[])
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
    let response = held
        .send(&post(address, "/held"), &[])
        .await
        .expect("response");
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
    let response = idle
        .send(&post(address, "/idle"), &[])
        .await
        .expect("response");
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
            .send(&post(address, "/ping"), &[])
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

async fn early(_request: http::Request<RequestBody>) -> http::Response<Bytes> {
    reply(StatusCode::OK, "early")
}

#[tokio::test]
async fn a_complete_response_survives_the_server_ending_the_request_early() {
    let identity = pair();
    let running = start(&identity, early);
    let client = client(&identity.authority, running.address);
    let body: Vec<Bytes> = (0..256)
        .map(|_| Bytes::from(vec![b'x'; 16 * 1024]))
        .collect();
    for _ in 0..20 {
        let response = client
            .send(&post(running.address, "/early"), &body)
            .await
            .expect("response");
        assert_eq!(response.head.status, StatusCode::OK);
        assert_eq!(read_all(response.body).await, b"early");
    }
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn held_after_timeout(request: http::Request<RequestBody>) -> http::Response<Bytes> {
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
    let mut request = post(running.address, "/held");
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
                std::future::pending::<http::Response<Bytes>>().await
            }
        },
        Duration::from_millis(300),
    );
    let address = running.address;
    let stuck = client(&identity.authority, address);
    let waiting =
        tokio::spawn(async move { stuck.send(&post(address, "/stuck"), &[]).await.is_ok() });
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
    assert!(!waiting.await.expect("waiting client"));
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
    let mut request = post(running.address, "/reset");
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

#[tokio::test]
async fn a_drain_deadline_counts_responses_still_waiting_for_acknowledgement() {
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let released = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let on_release = Arc::clone(&released);
    let running = start_draining(
        &identity,
        move |_request| {
            let entered = Arc::clone(&on_enter);
            let released = Arc::clone(&on_release);
            async move {
                entered.notify_one();
                released.notified().await;
                reply(StatusCode::OK, vec![b'x'; 64 * 1024])
            }
        },
        Duration::from_millis(300),
    );
    let relay = relay(running.address, Duration::from_secs(5)).await;
    let address = relay.address;
    let client = client(&identity.authority, address);
    let fetching =
        tokio::spawn(async move { client.send(&post(address, "/large"), &[]).await.is_ok() });
    entered.notified().await;
    relay.slow.store(true, Ordering::SeqCst);
    released.notify_one();
    let _ = running.stop.send(());
    let drained = running.serving.await.expect("serve");
    fetching.abort();
    assert_eq!(
        drained,
        Drained::Forced {
            requests: 0,
            deliveries: 1
        }
    );
}

struct Relay {
    address: SocketAddr,
    slow: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn relay(server: SocketAddr, delay: Duration) -> Relay {
    let front = Arc::new(
        UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("front"),
    );
    let back = Arc::new(
        UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("back"),
    );
    back.connect(server).await.expect("connect relay");
    let address = front.local_addr().expect("relay address");
    let slow = Arc::new(AtomicBool::new(false));
    let delayed = Arc::clone(&slow);
    let task = tokio::spawn(async move {
        let (mut inbound, mut outbound) = ([0_u8; 2048], [0_u8; 2048]);
        let mut peer = None;
        loop {
            tokio::select! {
                received = front.recv_from(&mut inbound) => {
                    let Ok((length, from)) = received else { return };
                    peer = Some(from);
                    let packet = inbound[..length].to_vec();
                    let back = Arc::clone(&back);
                    let wait = if delayed.load(Ordering::SeqCst) { delay } else { Duration::ZERO };
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = back.send(&packet).await;
                    });
                }
                received = back.recv(&mut outbound) => {
                    let Ok(length) = received else { return };
                    if let Some(peer) = peer {
                        let _ = front.send_to(&outbound[..length], peer).await;
                    }
                }
            }
        }
    });
    Relay {
        address,
        slow,
        task,
    }
}

#[tokio::test]
async fn a_finished_response_is_acknowledged_before_shutdown_closes_the_connection() {
    const SIZE: usize = 512 * 1024;
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let running = start_draining(
        &identity,
        move |_request| {
            let entered = Arc::clone(&on_enter);
            async move {
                entered.notify_one();
                reply(StatusCode::OK, vec![b'x'; SIZE])
            }
        },
        Duration::from_secs(10),
    );
    let relay = relay(running.address, Duration::from_millis(300)).await;
    let address = relay.address;
    let client = client(&identity.authority, address);
    let fetching = tokio::spawn(async move {
        let response = client.send(&post(address, "/large"), &[]).await?;
        let mut body = response.body;
        let mut length = 0;
        while let Some(chunk) = body.next().await? {
            length += chunk.len();
        }
        Ok::<_, Error>(length)
    });
    entered.notified().await;
    relay.slow.store(true, Ordering::SeqCst);
    let _ = running.stop.send(());
    assert_eq!(fetching.await.expect("fetch").expect("complete body"), SIZE);
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}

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

async fn abandons_a_pending_read(request: http::Request<RequestBody>) -> http::Response<Bytes> {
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
    let mut request = post(running.address, "/abandon");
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
        .send(&post(running.address, "/untrusted"), &[])
        .await
        .err()
        .expect("untrusted handshake");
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
            .send_request(post(running.address, "/kx"))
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
