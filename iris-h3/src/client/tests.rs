use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use bytes::Bytes;
use quinn::crypto::rustls::QuicServerConfig;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::sync::Notify;

use super::{Client, ClientOptions, DialGuard, GuardFuture, select_address};
use crate::testing::{Pair, client, only, pair, read_all};
use crate::{Kind, QuicSettings, client_config, parse_roots};

#[test]
fn dial_addresses_prefer_the_requested_family() {
    let v4: SocketAddr = "192.0.2.1:443".parse().expect("v4");
    let v6: SocketAddr = "[2001:db8::1]:443".parse().expect("v6");
    assert_eq!(select_address(&[v4, v6], true), Some(v6));
    assert_eq!(select_address(&[v6, v4], false), Some(v4));
    assert_eq!(select_address(&[v4], true), Some(v4));
    assert_eq!(select_address(&[], false), None);
}

fn server_endpoint(certificate: &str, key: &str) -> quinn::Endpoint {
    server_endpoint_using(
        certificate,
        key,
        rustls::crypto::aws_lc_rs::default_provider(),
    )
}

fn server_endpoint_using(
    certificate: &str,
    key: &str,
    provider: rustls::crypto::CryptoProvider,
) -> quinn::Endpoint {
    let certificate = CertificateDer::from_pem_slice(certificate.as_bytes()).expect("certificate");
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).expect("key");
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .expect("server identity");
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(tls).expect("QUIC server config"),
    ));
    quinn::Endpoint::server(config, SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("endpoint")
}

type H3Server = h3::server::Connection<h3_quinn::Connection, Bytes>;

async fn respond(connection: &mut H3Server) -> Option<()> {
    let resolver = connection.accept().await.ok()??;
    let (_, mut stream) = resolver.resolve_request().await.ok()?;
    stream.send_response(http::Response::new(())).await.ok()?;
    stream.finish().await.ok()
}

async fn accept(endpoint: &quinn::Endpoint) -> Option<(quinn::Connection, H3Server)> {
    let quic = endpoint.accept().await?.await.ok()?;
    let connection = H3Server::new(h3_quinn::Connection::new(quic.clone()))
        .await
        .ok()?;
    Some((quic, connection))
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
        let mut request = http::Request::new(());
        *request.uri_mut() = format!("https://localhost:{}/", address.port())
            .parse()
            .expect("uri");
        let response = client.send(&request, &[]).await.expect("response");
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
    assert!(
        matches!(
            reason,
            Ok(Some(quinn::ConnectionError::ApplicationClosed(_)))
        ),
        "{reason:?}"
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
    fn check(&self, _: IpAddr) -> GuardFuture<'_> {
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
    let roots = parse_roots(authority.as_bytes()).expect("roots");
    let config = client_config(&roots, QuicSettings::STACK).expect("client config");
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

fn request(address: SocketAddr) -> http::Request<()> {
    let mut request = http::Request::new(());
    *request.uri_mut() = format!("https://localhost:{}/", address.port())
        .parse()
        .expect("uri");
    request
}

async fn outcome(client: &Client, address: SocketAddr) -> Result<(), Kind> {
    client
        .send(&request(address), &[])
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
    client.endpoint(address).expect("endpoint");
    client.close().await;
    let reopened = client
        .endpoint(address)
        .map(drop)
        .map_err(|error| error.kind());
    assert_eq!(
        (client.endpoints().iter().all(Option::is_none), reopened),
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
        if let Ok(response) = client.send(&request(address), &[]).await {
            return response;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no response after reconnecting");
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
