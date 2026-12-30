use std::assert_matches;
use std::error::Error as _;
use std::fs::Permissions;
use std::future::ready;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::{NonZeroU32, NonZeroUsize};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use h3::error::Code;
use http::StatusCode;
use http_body_util::Full;
use quinn::crypto::rustls::QuicClientConfig;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::NamedGroup;
use rustls::client::{
    ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue,
};
use rustls::pki_types::{PrivateKeyDer, ServerName};
use rustls_pki_types::CertificateDer;
use tokio::sync::oneshot;

use super::{
    RequestBody, Server, ServerOptions, echo, options, post, post_head, raw_client, raw_quic,
    request_headers_frame, start_with,
};
use crate::testing::{Pair, client, files, pair};
use crate::{KeyFileAccess, Kind, QuicSettings, parse_trust_anchors};

const DRAIN: Duration = Duration::from_secs(1);

async fn quic(identity: &Pair, address: SocketAddr) -> quinn::Connection {
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    raw_quic(
        identity,
        address,
        provider,
        quinn::TransportConfig::default(),
    )
    .await
}

async fn blocked<T>(opening: impl Future<Output = T>) -> bool {
    tokio::time::timeout(Duration::from_millis(200), opening)
        .await
        .is_err()
}

#[tokio::test]
async fn one_connection_opens_only_the_configured_streams() {
    let identity = pair();
    let running = start_with(&identity, echo, DRAIN, |options| {
        options.header_read_timeout = Duration::from_secs(10);
        options.max_concurrent_streams = NonZeroU32::new(2).expect("streams");
    });
    let connection = quic(&identity, running.address).await;
    let first = connection.open_bi().await.expect("first request stream");
    let second = connection.open_bi().await.expect("second request stream");
    assert!(blocked(connection.open_bi()).await);
    let mut one_way = Vec::new();
    for _ in 0..32 {
        one_way.push(connection.open_uni().await.expect("one-way stream"));
    }
    assert!(blocked(connection.open_uni()).await);
    drop((first, second, one_way));
    connection.close(0_u8.into(), b"");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

async fn settled_mtu(size: Option<u16>) -> u16 {
    let identity = pair();
    let running = start_with(&identity, echo, DRAIN, |options| {
        options.quic.max_udp_payload_size = size;
    });
    let connection = quic(&identity, running.address).await;
    let mtu = || connection.stats().path.current_mtu;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while mtu() <= 1200 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    mtu()
}

#[tokio::test]
async fn a_udp_payload_limit_reaches_the_peer() {
    assert!(settled_mtu(None).await > 1200);
    assert_eq!(settled_mtu(Some(1200)).await, 1200);
}

#[tokio::test]
async fn a_configured_keep_alive_holds_an_idle_connection_open() {
    for keep_alive in [None, Some(Duration::from_millis(100))] {
        let identity = pair();
        let running = start_with(&identity, echo, DRAIN, |options| {
            options.quic = QuicSettings {
                keep_alive,
                idle_timeout: Some(Duration::from_millis(500)),
                ..QuicSettings::STACK
            };
        });
        let connection = quic(&identity, running.address).await;
        let closed = tokio::time::timeout(Duration::from_millis(1500), connection.closed()).await;
        assert_eq!(closed.is_err(), keep_alive.is_some(), "{closed:?}");
    }
}

#[tokio::test]
async fn heads_past_the_pending_limit_are_rejected_until_one_arrives() {
    let identity = pair();
    let running = start_with(&identity, echo, DRAIN, |options| {
        options.header_read_timeout = Duration::from_secs(10);
        options.max_pending_heads = Some(NonZeroUsize::MIN);
    });
    let (mut sender, connection, driving) = raw_client(&identity, running.address).await;
    let (mut held, _answer) = connection.open_bi().await.expect("held stream");
    held.write_all(&[0x01, 0x10, 0x00])
        .await
        .expect("partial headers");
    let (mut extra, mut refused) = connection.open_bi().await.expect("extra stream");
    extra.write_all(&[0x01]).await.expect("partial headers");
    let mut buffer = [0_u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(2), refused.read(&mut buffer))
        .await
        .expect("an answer before the head deadline");
    assert_matches!(
        read,
        Err(quinn::ReadError::Reset(code))
            if code.into_inner() == Code::H3_REQUEST_REJECTED.value()
    );
    assert_eq!(running.handle.activity().rejected_heads, 1);

    held.reset(0_u8.into()).expect("abandon the held head");
    let answered = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let mut stream = sender
                .send_request(post_head(running.address, "/after"))
                .await
                .expect("request");
            let _ = stream.finish().await;
            if let Ok(response) = stream.recv_response().await {
                return response.status();
            }
        }
    })
    .await
    .expect("the abandoned head frees its place");
    assert_eq!(answered, StatusCode::OK);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_head_that_times_out_frees_its_place() {
    let identity = pair();
    let running = start_with(&identity, echo, DRAIN, |options| {
        options.max_pending_heads = Some(NonZeroUsize::MIN);
    });
    let (_sender, connection, driving) = raw_client(&identity, running.address).await;
    for _ in 0..3 {
        let (mut send, mut answer) = connection.open_bi().await.expect("request stream");
        send.write_all(&[0x01]).await.expect("partial headers");
        let read = tokio::time::timeout(Duration::from_secs(2), answer.read_to_end(1))
            .await
            .expect("an answer after the head deadline");
        assert_matches!(read, Err(quinn::ReadToEndError::Read(_)));
    }
    assert_eq!(running.handle.activity().rejected_heads, 0);
    driving.abort();
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_arrived_heads_does_not_count_as_pending() {
    let identity = pair();
    let running = start_with(&identity, echo, DRAIN, |options| {
        options.max_pending_heads = NonZeroUsize::new(16);
    });
    let client = Arc::new(client(&identity.authority, running.address));
    let ready = client.send(post(running.address, "/first")).await;
    assert_eq!(ready.expect("first").head.status, StatusCode::OK);
    let mut burst = tokio::task::JoinSet::new();
    for _ in 0..32 {
        let client = Arc::clone(&client);
        let request = post(running.address, "/burst");
        burst.spawn(async move { client.send(request).await.map(|reply| reply.head.status) });
    }
    while let Some(status) = burst.join_next().await {
        assert_eq!(status.expect("request").expect("response"), StatusCode::OK);
    }
    assert_eq!(running.handle.activity().rejected_heads, 0);
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

struct ClientIdentity {
    authority: String,
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

fn client_identity() -> ClientIdentity {
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let authority = ca.self_signed(&ca_key).expect("CA certificate").pem();
    let key = KeyPair::generate().expect("client key");
    let certificate = CertificateParams::new(vec!["bot".to_owned()])
        .expect("client params")
        .signed_by(&key, &Issuer::new(ca, ca_key))
        .expect("client certificate");
    ClientIdentity {
        authority,
        certificate: certificate.der().clone(),
        key: PrivateKeyDer::try_from(key.serialize_der()).expect("client key"),
    }
}

#[derive(Debug, Default)]
struct Tickets(AtomicUsize);

impl ClientSessionStore for Tickets {
    fn set_kx_hint(&self, _server: ServerName<'static>, _group: NamedGroup) {}

    fn kx_hint(&self, _server: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }

    fn set_tls12_session(&self, _server: ServerName<'static>, _value: Tls12ClientSessionValue) {}

    fn tls12_session(&self, _server: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        None
    }

    fn remove_tls12_session(&self, _server: &ServerName<'static>) {}

    fn insert_tls13_ticket(&self, _server: ServerName<'static>, _value: Tls13ClientSessionValue) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn take_tls13_ticket(&self, _server: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        None
    }
}

async fn tickets_when_answered(
    server: &Pair,
    address: SocketAddr,
    identity: Option<&ClientIdentity>,
) -> Option<usize> {
    let anchors = parse_trust_anchors(server.authority.as_bytes()).expect("anchors");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(Arc::clone(anchors.store()));
    let mut tls = match identity {
        Some(identity) => builder
            .with_client_auth_cert(vec![identity.certificate.clone()], identity.key.clone_key())
            .expect("client identity"),
        None => builder.with_no_client_auth(),
    };
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let tickets = Arc::new(Tickets::default());
    tls.resumption = Resumption::store(Arc::<Tickets>::clone(&tickets));
    let config = QuicClientConfig::try_from(tls).expect("QUIC client config");
    let endpoint =
        quinn::Endpoint::client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("endpoint");
    let connection = endpoint
        .connect_with(
            quinn::ClientConfig::new(Arc::new(config)),
            address,
            "localhost",
        )
        .expect("connect")
        .await
        .ok()?;
    let (_driver, mut sender) = h3::client::new(h3_quinn::Connection::new(connection))
        .await
        .ok()?;
    let mut stream = sender.send_request(post_head(address, "/")).await.ok()?;
    stream.finish().await.ok()?;
    stream.recv_response().await.ok()?;
    Some(tickets.0.load(Ordering::Relaxed))
}

#[tokio::test]
async fn a_client_ca_admits_only_clients_it_signed() {
    let server = pair();
    let (trusted, stranger) = (client_identity(), client_identity());
    let directory = tempfile::tempdir().expect("tempdir");
    let ca_file = directory.path().join("client-ca.pem");
    std::fs::write(&ca_file, &trusted.authority).expect("write client CA");
    let running = start_with(&server, echo, DRAIN, |options| {
        options.client_ca_file = Some(ca_file);
    });
    for (identity, answered) in [
        (Some(&trusted), true),
        (Some(&stranger), false),
        (None, false),
    ] {
        let tickets = tickets_when_answered(&server, running.address, identity).await;
        assert_eq!(tickets.is_some(), answered);
    }
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn a_verified_client_certificate_cannot_be_reused_by_resuming_the_session() {
    let server = pair();
    let trusted = client_identity();
    let directory = tempfile::tempdir().expect("tempdir");
    let ca_file = directory.path().join("client-ca.pem");
    std::fs::write(&ca_file, &trusted.authority).expect("write client CA");
    for (client_ca_file, resumable) in [(None, true), (Some(ca_file), false)] {
        let running = start_with(&server, echo, DRAIN, |options| {
            options.client_ca_file = client_ca_file;
        });
        let tickets = tickets_when_answered(&server, running.address, Some(&trusted)).await;
        assert_eq!(tickets.expect("answered") > 0, resumable);
        let _ = running.stop.send(());
        running.serving.await.expect("serve");
    }
}

#[tokio::test]
async fn an_owner_only_server_refuses_a_key_others_can_read() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    let paths = files(directory.path());
    paths.write(&identity.certificate, &identity.key);
    std::fs::set_permissions(&paths.key, Permissions::from_mode(0o640)).expect("chmod key");
    let bound = [KeyFileAccess::GroupReadable, KeyFileAccess::OwnerOnly].map(|key_file_access| {
        let options = ServerOptions {
            key_file_access,
            ..options(directory.path())
        };
        Server::bind(&options).err().map(|error| error.kind())
    });
    assert_eq!(bound, [None, Some(Kind::Config)]);
}

async fn unanswered(_request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    std::future::pending().await
}

#[tokio::test]
async fn a_forced_close_reaches_the_client_before_the_server_runtime_stops() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let options = options(directory.path());
    let (bound, address) = oneshot::channel();
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("server runtime")
            .block_on(async {
                let server = Server::bind(&options).expect("bind");
                bound
                    .send(server.local_addr().expect("address"))
                    .expect("send address");
                server
                    .serve(unanswered, async {
                        let _ = stopped.await;
                        tokio::time::Instant::now()
                    })
                    .await
            })
    });
    let address = address.await.expect("address");
    let connection = quic(&identity, address).await;
    let (mut held, _answer) = connection.open_bi().await.expect("held stream");
    let headers = request_headers_frame(&format!("localhost:{}", address.port()));
    held.write_all(&headers).await.expect("request headers");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = stop.send(());
    let closed = tokio::time::timeout(Duration::from_secs(2), connection.closed()).await;
    assert_matches!(closed, Ok(quinn::ConnectionError::ApplicationClosed(_)));
    serving.join().expect("server thread");
}

fn bind_with_client_ca(directory: &Path, ca_file: &Path) -> crate::Error {
    let options = ServerOptions {
        client_ca_file: Some(ca_file.to_owned()),
        ..options(directory)
    };
    Server::bind(&options).expect_err("unusable client CA")
}

#[tokio::test]
async fn an_unusable_client_ca_fails_the_bind() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let ca_file = directory.path().join("client-ca.pem");
    let missing = bind_with_client_ca(directory.path(), &ca_file);
    let cause = missing
        .source()
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(
        (missing.kind(), cause),
        (Kind::Config, Some(std::io::ErrorKind::NotFound))
    );
    std::fs::write(&ca_file, "no certificate").expect("write client CA");
    let empty = bind_with_client_ca(directory.path(), &ca_file);
    assert_eq!(empty.kind(), Kind::Config);
}

#[tokio::test]
async fn an_occupied_address_keeps_the_io_error_as_its_source() {
    let occupied = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("occupied socket");
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let options = ServerOptions {
        address: occupied.local_addr().expect("occupied address"),
        ..options(directory.path())
    };
    let error = Server::bind(&options).expect_err("occupied address");
    let cause = error
        .source()
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(
        (error.kind(), cause),
        (Kind::Failed, Some(std::io::ErrorKind::AddrInUse))
    );
}

#[tokio::test]
async fn attempts_queued_before_shutdown_are_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let identity = pair();
    files(directory.path()).write(&identity.certificate, &identity.key);
    let server = Server::bind(&options(directory.path())).expect("bind");
    let address = server.local_addr().expect("address");
    let attempts: Vec<_> = (0..8)
        .map(|_| {
            let client = client(&identity.authority, address);
            tokio::spawn(async move {
                let started = tokio::time::Instant::now();
                let failed = client.send(post(address, "/")).await.err();
                (failed.map(|error| error.kind()), started.elapsed())
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    server.serve(echo, ready(deadline)).await;
    for attempt in attempts {
        let (failed, elapsed) = attempt.await.expect("attempt");
        assert_eq!(failed, Some(Kind::Failed));
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    }
}
