use std::assert_matches;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{Empty, Full};
use tokio::sync::Notify;

use super::{CanonicalIp, Client, ClientOptions, DialGuard, GuardFuture, dial_host};
use crate::connection::start;
use crate::testing::{
    H3Server, Pair, accept, client, only, pair, read_all, server_endpoint, server_endpoint_using,
};
use crate::{Kind, QuicSettings, client_config, parse_trust_anchors};

async fn respond(connection: &mut H3Server) -> Option<()> {
    let resolver = connection.accept().await.ok()??;
    let (_, mut stream) = resolver.resolve_request().await.ok()?;
    stream.send_response(http::Response::new(())).await.ok()?;
    stream.finish().await.ok()
}

async fn answer_once(endpoint: quinn::Endpoint) -> Option<quinn::ConnectionError> {
    let (quic, mut connection) = accept(&endpoint).await?;
    respond(&mut connection).await?;
    while let Ok(Some(_)) = connection.accept().await {}
    quic.close_reason()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn request_then_close(authority: &str, address: SocketAddr) {
    runtime().block_on(async {
        let client = client(authority, address);
        let mut request = http::Request::new(Empty::<Bytes>::new());
        *request.uri_mut() = format!("https://localhost:{}/", address.port())
            .parse()
            .expect("uri");
        let response = client.send(request).await.expect("response");
        assert_eq!(read_all(response.body).await, b"");
        client.close().await;
    });
}

#[test]
fn a_closed_client_tells_the_server_before_its_runtime_ends() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let (bound, address) = mpsc::channel();
    let server = std::thread::spawn(move || {
        runtime().block_on(async move {
            let endpoint = server_endpoint(&certificate, &key);
            bound
                .send(endpoint.local_addr().expect("address"))
                .expect("bound");
            tokio::time::timeout(Duration::from_secs(2), answer_once(endpoint)).await
        })
    });
    request_then_close(&authority, address.recv().expect("address"));
    let reason = server.join().expect("server thread");
    assert_matches!(
        reason,
        Ok(Some(quinn::ConnectionError::ApplicationClosed(_)))
    );
}

#[test]
fn the_client_completes_handshakes_with_post_quantum_only_and_classical_only_servers() {
    for group in [
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
    ] {
        let Pair {
            authority,
            certificate,
            key,
        } = pair();
        let (bound, address) = mpsc::channel();
        let server = std::thread::spawn(move || {
            runtime().block_on(async move {
                let endpoint = server_endpoint_using(&certificate, &key, only(group));
                bound
                    .send(endpoint.local_addr().expect("address"))
                    .expect("bound");
                tokio::time::timeout(Duration::from_secs(2), answer_once(endpoint)).await
            })
        });
        request_then_close(&authority, address.recv().expect("address"));
        let answered = server.join().expect("server thread");
        assert!(answered.is_ok(), "{:?}: {answered:?}", group.name());
    }
}

#[derive(Default)]
struct Counted {
    calls: AtomicUsize,
    entered: Notify,
    stall: bool,
}

impl DialGuard for Counted {
    fn check(&self, _: CanonicalIp) -> GuardFuture<'_> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.entered.notify_one();
        let stall = self.stall;
        Box::pin(async move {
            if stall {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(())
        })
    }
}

fn guarded(authority: &str, address: SocketAddr, guard: Arc<Counted>) -> Client {
    let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: address.ip().to_string(),
            port: address.port(),
            server_name: Some("localhost".to_owned()),
            guard: Some(guard),
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

fn request(address: SocketAddr) -> http::Request<Empty<Bytes>> {
    let mut request = http::Request::new(Empty::new());
    *request.uri_mut() = format!("https://localhost:{}/", address.port())
        .parse()
        .expect("uri");
    request
}

async fn outcome(client: &Client, address: SocketAddr) -> Result<(), Kind> {
    client
        .send(request(address))
        .await
        .map(drop)
        .map_err(|error| error.kind())
}

#[tokio::test]
async fn close_interrupts_a_dial_and_refuses_later_sends() {
    let Pair { authority, .. } = pair();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 9));
    let guard = Arc::new(Counted {
        stall: true,
        ..Counted::default()
    });
    let client = Arc::new(guarded(&authority, address, Arc::clone(&guard)));
    let sending = tokio::spawn({
        let client = Arc::clone(&client);
        async move { outcome(&client, address).await }
    });
    guard.entered.notified().await;
    tokio::time::timeout(Duration::from_secs(1), client.close())
        .await
        .expect("close does not wait for the dial");
    let first = tokio::time::timeout(Duration::from_secs(1), sending)
        .await
        .expect("the dialing send ends")
        .expect("send task");
    let later = outcome(&client, address).await;
    assert_eq!(
        (first, later, guard.calls.load(Ordering::Relaxed)),
        (Err(Kind::Closed), Err(Kind::Closed), 1)
    );
}

#[tokio::test]
async fn concurrent_sends_share_one_dial() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (_quic, mut connection) = accept(&endpoint).await?;
        respond(&mut connection).await?;
        respond(&mut connection).await?;
        while let Ok(Some(_)) = connection.accept().await {}
        Some(())
    });
    let guard = Arc::new(Counted::default());
    let client = guarded(&authority, address, Arc::clone(&guard));
    let sent = tokio::join!(outcome(&client, address), outcome(&client, address));
    client.close().await;
    let finished = server.await.expect("server task");
    assert_eq!(
        (sent, finished, guard.calls.load(Ordering::Relaxed)),
        ((Ok(()), Ok(())), Some(()), 1)
    );
}

#[tokio::test]
async fn a_stopped_endpoint_is_replaced_on_the_next_dial() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (_quic, mut connection) = accept(&endpoint).await?;
        respond(&mut connection).await?;
        while let Ok(Some(_)) = connection.accept().await {}
        Some(())
    });
    let client = client(&authority, address);
    client
        .endpoint(address)
        .expect("endpoint")
        .close(0_u32.into(), b"");
    let first = outcome(&client, address).await;
    let second = outcome(&client, address).await;
    assert_eq!((first, second), (Err(Kind::Failed), Ok(())));
    client.close().await;
    let finished = tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("server ends")
        .expect("server task");
    assert_eq!(finished, Some(()));
}

#[tokio::test]
async fn close_releases_the_cached_endpoints() {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 9));
    let client = client(&pair().authority, address);
    let _ = client.endpoint(address).expect("endpoint");
    client.close().await;
    let reopened = client
        .endpoint(address)
        .map(drop)
        .map_err(|error| error.kind());
    assert_eq!(
        (
            matches!(*client.endpoints(), super::Endpoints::Private([None, None])),
            reopened
        ),
        (true, Err(Kind::Closed))
    );
}

async fn answer_until_idle(quic: quinn::Connection, mut connection: H3Server) -> Option<()> {
    let answered = respond(&mut connection).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Ok(Some(_)) = connection.accept().await {}
    })
    .await;
    drop(quic);
    answered
}

#[test]
fn a_client_reconnects_after_the_runtime_that_drove_its_connection_ends() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let (bound, address) = mpsc::channel();
    let server = std::thread::spawn(move || {
        runtime().block_on(async move {
            let endpoint = server_endpoint(&certificate, &key);
            bound
                .send(endpoint.local_addr().expect("address"))
                .expect("bound");
            let mut answering = Vec::new();
            for _ in 0..2 {
                let (quic, connection) =
                    tokio::time::timeout(Duration::from_secs(2), accept(&endpoint))
                        .await
                        .ok()??;
                answering.push(tokio::spawn(answer_until_idle(quic, connection)));
            }
            for answer in answering {
                answer.await.ok()??;
            }
            Some(())
        })
    });
    let address = address.recv().expect("address");
    let (client, before) = runtime().block_on(async {
        let client = client(&authority, address);
        let before = outcome(&client, address).await;
        (client, before)
    });
    let after = runtime().block_on(async {
        let stopped = tokio::time::timeout(Duration::from_secs(2), outcome(&client, address)).await;
        let fresh = tokio::time::timeout(Duration::from_secs(2), outcome(&client, address)).await;
        client.close().await;
        (stopped, fresh)
    });
    let finished = server.join().expect("server thread");
    assert_eq!(
        (before, after, finished),
        (Ok(()), (Ok(Err(Kind::Failed)), Ok(Ok(()))), Some(()))
    );
}

async fn answered(client: &Client, address: SocketAddr) -> crate::Response {
    for _ in 0..50 {
        if let Ok(response) = client.send(request(address)).await {
            return response;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no response after reconnecting");
}

#[tokio::test]
async fn shared_socket_keeps_separate_connections_and_independent_client_shutdown() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let server = server_endpoint(&certificate, &key);
    let address = server.local_addr().expect("address");
    let socket = super::ClientEndpoint::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .expect("local socket");
    let new_client = || {
        let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
        socket.client(
            client_config(&anchors, QuicSettings::STACK).expect("config"),
            ClientOptions {
                host: address.ip().to_string(),
                port: address.port(),
                server_name: Some("localhost".to_owned()),
                guard: None,
                handshake_timeout: Some(Duration::from_secs(2)),
            },
        )
    };
    let (first, second) = (new_client(), new_client());
    let task = tokio::spawn(async move {
        let (one, mut first) = accept(&server).await.expect("first handshake");
        respond(&mut first).await.expect("first response");
        let (two, mut second) = accept(&server).await.expect("second handshake");
        respond(&mut second).await.expect("second response");
        assert_eq!(one.remote_address(), two.remote_address());
        let _ = one.closed().await;
        respond(&mut second).await.expect("surviving connection");
        let _ = two.closed().await;
    });
    tokio::time::timeout(Duration::from_secs(5), async move {
        assert_eq!(outcome(&first, address).await, Ok(()));
        assert_eq!(outcome(&second, address).await, Ok(()));
        first.close().await;
        assert_eq!(outcome(&first, address).await, Err(Kind::Closed));
        assert_eq!(outcome(&second, address).await, Ok(()));
        second.close().await;
        task.await.expect("server");
    })
    .await
    .expect("bounded exchange");
}

#[tokio::test]
async fn a_shared_socket_refuses_a_udp_payload_size_it_cannot_apply() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let server = server_endpoint(&certificate, &key);
    let address = server.local_addr().expect("address");
    tokio::spawn(async move { while answer_once(server.clone()).await.is_some() {} });
    let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let socket = super::ClientEndpoint::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .expect("local socket");
    for (size, expected) in [
        (None, Ok(())),
        (Some(1472), Ok(())),
        (Some(1400), Err(Kind::Config)),
    ] {
        let mut quic = QuicSettings::STACK;
        quic.max_udp_payload_size = size;
        let config = client_config(&anchors, quic).expect("config");
        let mut options = ClientOptions::new(address.ip().to_string(), address.port());
        options.server_name = Some("localhost".to_owned());
        options.handshake_timeout = Some(Duration::from_secs(2));
        let client = socket.client(config, options);
        assert_eq!(outcome(&client, address).await, expected, "{size:?}");
        client.close().await;
    }
}

#[tokio::test]
async fn a_reconnect_reuses_the_client_socket() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let (read, mut done) = tokio::sync::mpsc::channel::<()>(1);
    let server = tokio::spawn(async move {
        let mut remotes = Vec::new();
        for _ in 0..2 {
            let (quic, mut connection) = accept(&endpoint).await.expect("accept");
            remotes.push(quic.remote_address());
            respond(&mut connection).await.expect("respond");
            done.recv().await;
            quic.close(0_u32.into(), b"");
        }
        remotes
    });
    let client = client(&authority, address);
    for _ in 0..2 {
        let response = answered(&client, address).await;
        assert_eq!(read_all(response.body).await, b"");
        read.send(()).await.expect("server waiting");
    }
    let remotes = server.await.expect("server task");
    client.close().await;
    assert_eq!(remotes[0], remotes[1]);
}

#[tokio::test]
async fn close_ends_a_forgotten_connection_that_a_body_still_holds() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let (goaway_sent, goaway) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (quic, mut first) = accept(&endpoint).await.expect("accept first");
        let resolver = first.accept().await.expect("accept").expect("request");
        let (_, mut stream) = resolver.resolve_request().await.expect("resolve");
        stream
            .send_response(http::Response::new(()))
            .await
            .expect("response");
        stream
            .send_data(Bytes::from_static(b"partial"))
            .await
            .expect("data");
        first.shutdown(0).await.expect("goaway");
        goaway_sent.send(()).expect("client waiting");
        let (_, mut second) = accept(&endpoint).await.expect("accept second");
        respond(&mut second).await.expect("respond");
        let closed = tokio::time::timeout(Duration::from_secs(2), quic.closed()).await;
        drop(stream);
        closed.is_ok()
    });
    let client = client(&authority, address);
    let held = client.send(request(address)).await.expect("first response");
    goaway.await.expect("goaway sent");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let fresh = client.send(request(address)).await.expect("fresh response");
    assert_eq!(read_all(fresh.body).await, b"");
    client.close().await;
    let closed = server.await.expect("server task");
    drop(held);
    assert!(closed, "the forgotten connection stayed open after close");
}

fn unguarded(authority: &str, host: &str, port: u16, server_name: Option<&str>) -> Client {
    let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: host.to_owned(),
            port,
            server_name: server_name.map(str::to_owned),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

#[derive(Default)]
struct RecordingGuard {
    seen: Mutex<Vec<CanonicalIp>>,
}

impl DialGuard for RecordingGuard {
    fn check(&self, address: CanonicalIp) -> GuardFuture<'_> {
        self.seen.lock().expect("seen").push(address);
        Box::pin(std::future::ready(Err(
            std::io::Error::other("denied").into()
        )))
    }
}

#[tokio::test]
async fn unguarded_client_rejects_unspecified_addresses() {
    let Pair { authority, .. } = pair();
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 9));
    for host in [
        "0.0.0.0",
        "::",
        "[::]",
        "::ffff:0.0.0.0",
        "[::ffff:0.0.0.0]",
        "::ffff:0:0",
    ] {
        let client = unguarded(&authority, host, address.port(), Some("localhost"));
        let result = outcome(&client, address).await;
        assert_eq!(result, Err(Kind::Unusable), "{host}");
    }
}

#[test]
fn dial_host_detects_ipv6_literals_with_or_without_brackets() {
    let cases = [
        ("[::1]", ("::1", true)),
        ("::1", ("::1", true)),
        ("[2001:db8::1]", ("2001:db8::1", true)),
        ("2001:db8::1", ("2001:db8::1", true)),
        ("127.0.0.1", ("127.0.0.1", false)),
        ("localhost", ("localhost", false)),
        ("example.com:443", ("example.com:443", false)),
        ("[localhost]", ("[localhost]", false)),
        ("[127.0.0.1]", ("[127.0.0.1]", false)),
        ("[]", ("[]", false)),
        ("[fe80::1%eth0]", ("[fe80::1%eth0]", false)),
        ("[::1", ("[::1", false)),
    ];
    for (input, expected) in cases {
        assert_eq!(dial_host(input), expected, "{input}");
    }
}

#[tokio::test]
async fn bracketed_ipv6_host_resolves_without_brackets() {
    let Pair { authority, .. } = pair();
    let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    let address = SocketAddr::from((Ipv6Addr::LOCALHOST, 443));
    for (host, expected) in [
        (
            "[::1]",
            CanonicalIp::try_new(IpAddr::V6(Ipv6Addr::LOCALHOST)).expect("canonical"),
        ),
        (
            "[2001:db8::1]",
            CanonicalIp::try_new("2001:db8::1".parse::<IpAddr>().expect("ipv6"))
                .expect("canonical"),
        ),
    ] {
        let guard = Arc::new(RecordingGuard::default());
        let client = Client::new(
            config.clone(),
            ClientOptions {
                host: host.to_owned(),
                port: address.port(),
                server_name: None,
                guard: Some(Arc::clone(&guard) as Arc<dyn DialGuard>),
                handshake_timeout: Some(Duration::from_secs(2)),
            },
        );
        let result = outcome(&client, address).await;
        assert_eq!(result, Err(Kind::Denied), "{host}");
        assert_eq!(*guard.seen.lock().expect("seen"), vec![expected], "{host}");
    }
}

#[tokio::test]
async fn dropping_a_client_closes_its_connection_and_endpoints() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (quic, mut connection) = accept(&endpoint).await?;
        respond(&mut connection).await?;
        let reason = tokio::time::timeout(Duration::from_secs(2), quic.closed()).await;
        Some(reason)
    });
    let client = client(&authority, address);
    let response = client.send(request(address)).await.expect("response");
    assert_eq!(read_all(response.body).await, b"");
    let closed = client.closed.subscribe();
    let cached_endpoint = client.endpoint(address).expect("endpoint");
    let config = client.config.clone();
    drop(client);
    assert!(*closed.borrow());
    assert_matches!(
        start(&cached_endpoint, &config, address, "localhost"),
        Err(quinn::ConnectError::EndpointStopping)
    );
    let reason = server.await.expect("server task");
    assert_matches!(
        reason,
        Some(Ok(quinn::ConnectionError::ApplicationClosed(_)))
    );
}

struct Gated {
    entered: mpsc::SyncSender<()>,
    release: Notify,
}

impl DialGuard for Gated {
    fn check(&self, _: CanonicalIp) -> GuardFuture<'_> {
        let _ = self.entered.try_send(());
        Box::pin(async move {
            self.release.notified().await;
            Ok(())
        })
    }
}

type ClosedOutcome = Option<Result<quinn::ConnectionError, tokio::time::error::Elapsed>>;

struct AcceptingServer {
    address: SocketAddr,
    accepted: mpsc::Receiver<()>,
    handle: std::thread::JoinHandle<ClosedOutcome>,
}

fn spawn_accept_until_closed(certificate: String, key: String) -> AcceptingServer {
    let (bound_tx, bound_rx) = mpsc::channel();
    let (accepted_tx, accepted) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        runtime().block_on(async move {
            let endpoint = server_endpoint(&certificate, &key);
            bound_tx
                .send(endpoint.local_addr().expect("address"))
                .expect("bound");
            let (quic, _connection) = accept(&endpoint).await?;
            let _ = accepted_tx.send(());
            Some(tokio::time::timeout(Duration::from_secs(2), quic.closed()).await)
        })
    });
    AcceptingServer {
        address: bound_rx.recv().expect("address"),
        accepted,
        handle,
    }
}

fn guarded_client(authority: &str, address: SocketAddr, guard: Arc<dyn DialGuard>) -> Client {
    let anchors = parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: address.ip().to_string(),
            port: address.port(),
            server_name: Some("localhost".to_owned()),
            guard: Some(guard),
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

fn spawn_connect(client: Arc<Client>) -> std::thread::JoinHandle<Result<(), Kind>> {
    std::thread::spawn(move || {
        runtime().block_on(async move {
            tokio::time::timeout(Duration::from_secs(2), client.connection())
                .await
                .expect("connection returns")
                .map(drop)
                .map_err(|error| error.kind())
        })
    })
}

#[test]
fn close_racing_with_post_dial_cache_store_closes_the_fresh_connection() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let server = spawn_accept_until_closed(certificate, key);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let guard = Arc::new(Gated {
        entered: entered_tx,
        release: Notify::new(),
    });
    let client = Arc::new(guarded_client(
        &authority,
        server.address,
        Arc::clone(&guard) as _,
    ));
    let connecting = spawn_connect(Arc::clone(&client));
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("guard entered");
    let hold = client.cache();
    guard.release.notify_one();
    server
        .accepted
        .recv_timeout(Duration::from_secs(2))
        .expect("server accepts");
    let dialed_by = std::time::Instant::now() + Duration::from_secs(2);
    while client.closed.receiver_count() > 0 {
        assert!(std::time::Instant::now() < dialed_by, "dial did not finish");
        std::thread::yield_now();
    }
    client.closed.send_replace(true);
    drop(hold);
    let dialed = connecting.join().expect("connect thread");
    let reason = server.handle.join().expect("server thread");
    assert_eq!(
        (dialed, client.cache().is_none()),
        (Err(Kind::Closed), true)
    );
    assert_matches!(
        reason,
        Some(Ok(quinn::ConnectionError::ApplicationClosed(_)))
    );
}

#[test]
fn canonical_ip_unmaps_ipv4_and_rejects_unspecified() {
    let mapped: IpAddr = "::ffff:127.0.0.1".parse().expect("mapped");
    let canonical = CanonicalIp::try_new(mapped).expect("canonical");
    assert_eq!(canonical.as_ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(canonical.to_string(), "127.0.0.1");
    for raw in ["0.0.0.0", "::", "::ffff:0.0.0.0"] {
        let ip: IpAddr = raw.parse().expect("ip");
        let error = CanonicalIp::try_new(ip).expect_err(raw);
        assert_eq!(error.kind(), Kind::Unusable);
    }
}

#[tokio::test]
async fn forget_ignores_an_older_connection_after_replacement() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let mut accepted = Vec::new();
        for _ in 0..2 {
            let (quic, connection) = accept(&endpoint).await.expect("accept");
            accepted.push((quic, connection));
        }
        accepted
    });
    let client = client(&authority, address);
    let stale = client.connection().await.expect("first connection");
    client.forget(&stale);
    let fresh = client.connection().await.expect("replacement connection");
    assert!(!Arc::ptr_eq(&stale, &fresh));
    client.forget(&stale);
    let current = client.connection().await.expect("cached replacement");
    assert!(Arc::ptr_eq(&fresh, &current));
    client.close().await;
    drop(server.await.expect("server"));
}

#[tokio::test]
async fn a_rejected_empty_request_is_retried_on_a_new_connection() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let client = client(&identity.authority, address);
    let uri: http::Uri = format!("https://localhost:{}/retry?part=2", address.port())
        .parse()
        .expect("uri");
    let request = http::Request::put(uri.clone())
        .header("x-request-id", "retry-me")
        .header("accept", "application/json")
        .body(Empty::<Bytes>::new())
        .expect("request");
    let serve = async {
        let (_quic, mut first) = accept(&endpoint).await.expect("first connection");
        let resolver = first.accept().await.expect("accept").expect("request");
        let (original, mut stream) = resolver.resolve_request().await.expect("headers");
        assert_eq!(original.method(), http::Method::PUT);
        assert_eq!(original.uri(), &uri);
        assert_eq!(original.headers()["x-request-id"], "retry-me");
        assert_eq!(original.headers()["accept"], "application/json");
        stream.stop_stream(h3::error::Code::H3_REQUEST_REJECTED);
        let (quic, mut second) = accept(&endpoint).await.expect("retry connection");
        let resolver = second.accept().await.expect("accept").expect("retry");
        let (replayed, mut stream) = resolver.resolve_request().await.expect("retry headers");
        assert_eq!(replayed.method(), original.method());
        assert_eq!(replayed.uri(), original.uri());
        assert_eq!(replayed.headers(), original.headers());
        stream
            .send_response(http::Response::new(()))
            .await
            .expect("response");
        stream.finish().await.expect("finish");
        (quic, second)
    };
    let exchange = std::pin::pin!(async { tokio::join!(client.send(request), serve) });
    let (response, _peer) = tokio::time::timeout(Duration::from_secs(3), exchange)
        .await
        .expect("retry on a fresh connection");
    let response = response.expect("retry response");
    assert_eq!(response.head.status, http::StatusCode::OK);
    assert_eq!(read_all(response.body).await, b"");
}

#[tokio::test]
async fn goaway_after_open_stream_does_not_retry_request_with_body() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let accepted = Arc::new(AtomicUsize::new(0));
    let server_accepted = Arc::clone(&accepted);
    let server = tokio::spawn(async move {
        let (_quic, mut first) = accept(&endpoint).await.expect("accept first");
        let resolver = first.accept().await.expect("accept").expect("request");
        let (_, mut stream) = resolver.resolve_request().await.expect("resolve");
        server_accepted.fetch_add(1, Ordering::Relaxed);
        first.shutdown(0).await.expect("goaway");
        stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
        let second = tokio::time::timeout(Duration::from_millis(200), accept(&endpoint)).await;
        assert!(second.is_err(), "opened stream must not redial and retry");
    });
    let client = client(&authority, address);
    let mut request = http::Request::new(Full::new(Bytes::from_static(b"payload")));
    *request.method_mut() = http::Method::POST;
    *request.uri_mut() = format!("https://localhost:{}/", address.port())
        .parse()
        .expect("uri");
    let error = client.send(request).await.expect_err("stream reset");
    assert_eq!(error.kind(), Kind::Failed);
    assert_eq!(accepted.load(Ordering::Relaxed), 1);
    client.close().await;
    server.await.expect("server");
}
