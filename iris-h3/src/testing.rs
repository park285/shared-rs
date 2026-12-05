use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};

use crate::{Client, ClientOptions, QuicSettings, RecvBody, client_config, parse_roots};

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
        std::fs::write(&self.cert, cert_pem).expect("write certificate");
        std::fs::write(&self.key, key_pem).expect("write key");
    }
}

pub fn client(authority: &str, address: SocketAddr) -> Client {
    client_for(authority, address, "localhost")
}

pub fn client_for(roots_pem: &str, address: SocketAddr, server_name: &str) -> Client {
    let roots = parse_roots(roots_pem.as_bytes()).expect("roots");
    let config = client_config(&roots, QuicSettings::STACK).expect("client config");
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
