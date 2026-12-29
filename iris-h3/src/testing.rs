use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use quinn::crypto::rustls::QuicServerConfig;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};

use crate::{Client, ClientOptions, QuicSettings, RecvBody, client_config, parse_trust_anchors};

pub type H3Server = h3::server::Connection<h3_quinn::Connection, Bytes>;

pub fn server_endpoint(certificate: &str, key: &str) -> quinn::Endpoint {
    server_endpoint_using(
        certificate,
        key,
        rustls::crypto::aws_lc_rs::default_provider(),
    )
}

pub fn server_endpoint_using(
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
    tls.max_early_data_size = u32::MAX;
    let config = quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(tls).expect("QUIC server config"),
    ));
    quinn::Endpoint::server(config, SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("endpoint")
}

pub async fn accept(endpoint: &quinn::Endpoint) -> Option<(quinn::Connection, H3Server)> {
    let quic = endpoint.accept().await?.await.ok()?;
    let connection = H3Server::new(h3_quinn::Connection::new(quic.clone()))
        .await
        .ok()?;
    Some((quic, connection))
}

pub struct Pair {
    pub authority: String,
    pub certificate: String,
    pub key: String,
}

pub fn pair() -> Pair {
    pair_for("localhost")
}

pub fn pair_for(name: &str) -> Pair {
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "synthetic h3 test CA");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca = ca_params.self_signed(&ca_key).expect("CA certificate");
    let issuer = Issuer::new(ca_params, ca_key);
    let mut leaf = CertificateParams::new(vec![name.to_owned()]).expect("leaf params");
    leaf.distinguished_name.push(DnType::CommonName, name);
    leaf.is_ca = IsCa::ExplicitNoCa;
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let leaf_key = KeyPair::generate().expect("leaf key");
    let certificate = leaf
        .signed_by(&leaf_key, &issuer)
        .expect("leaf certificate");
    Pair {
        authority: ca.pem(),
        certificate: certificate.pem(),
        key: leaf_key.serialize_pem(),
    }
}

pub struct Files {
    pub cert: PathBuf,
    pub key: PathBuf,
}

pub fn files(directory: &Path) -> Files {
    Files {
        cert: directory.join("server.crt"),
        key: directory.join("server.key"),
    }
}

impl Files {
    pub fn write(&self, cert_pem: &str, key_pem: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&self.cert, cert_pem).expect("write certificate");
        std::fs::write(&self.key, key_pem).expect("write key");
        std::fs::set_permissions(&self.key, std::fs::Permissions::from_mode(0o600))
            .expect("chmod key");
    }
}

pub fn client(authority: &str, address: SocketAddr) -> Client {
    client_for(authority, address, "localhost")
}

pub fn client_for(roots_pem: &str, address: SocketAddr, server_name: &str) -> Client {
    let anchors = parse_trust_anchors(roots_pem.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: address.ip().to_string(),
            port: address.port(),
            server_name: Some(server_name.to_owned()),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

pub fn headers_frame(fields: &[u8]) -> Vec<u8> {
    let length = u32::try_from(fields.len()).expect("frame length") | 0x8000_0000;
    let mut frame = vec![0x01];
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(fields);
    frame
}

pub async fn read_all(mut body: RecvBody) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await.expect("response body") {
        bytes.extend_from_slice(&chunk);
    }
    bytes
}

pub fn only(
    group: &'static dyn rustls::crypto::SupportedKxGroup,
) -> rustls::crypto::CryptoProvider {
    rustls::crypto::CryptoProvider {
        kx_groups: vec![group],
        ..rustls::crypto::aws_lc_rs::default_provider()
    }
}
