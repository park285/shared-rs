use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use bytes::Bytes;
use quinn::crypto::rustls::QuicServerConfig;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};

use super::select_address;
use crate::testing::{Pair, client, pair, read_all};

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
    let certificate = CertificateDer::from_pem_slice(certificate.as_bytes()).expect("certificate");
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).expect("key");
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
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
