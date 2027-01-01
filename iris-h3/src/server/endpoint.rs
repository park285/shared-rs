use std::net::UdpSocket;
use std::path::Path;
use std::sync::Arc;

use quinn::crypto::rustls::QuicServerConfig;
use rustls::RootCertStore;
use rustls::crypto::CryptoProvider;
use rustls::server::WebPkiClientVerifier;
use rustls::server::danger::ClientCertVerifier;
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;

use super::options::ServerOptions;
use crate::certificate::Certificates;
use crate::error::{Error, Kind, Source};
use crate::pemfile;

const ALPN_H3: &[u8] = b"h3";
const MAX_CONCURRENT_UNI_STREAMS: u32 = 32;

fn config_error(context: &str, error: impl Into<Source>) -> Error {
    Error::caused(Kind::Config, context, error)
}

fn client_verifier(
    ca_file: Option<&Path>,
    provider: Arc<CryptoProvider>,
) -> Result<Arc<dyn ClientCertVerifier>, Error> {
    let Some(ca_file) = ca_file else {
        return Ok(WebPkiClientVerifier::no_client_auth());
    };
    let pem = pemfile::read(ca_file)
        .map_err(|error| config_error("read h3 client CA certificate file", error))?;
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        let certificate =
            certificate.map_err(|error| config_error("parse h3 client CA certificate", error))?;
        roots
            .add(certificate)
            .map_err(|error| config_error("parse h3 client CA certificate", error))?;
    }
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
        .build()
        .map_err(|error| config_error("h3 client certificate verifier", error))?;
    Ok(verifier)
}

fn server_config(
    options: &ServerOptions,
    certificates: Arc<Certificates>,
) -> Result<quinn::ServerConfig, Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = client_verifier(options.client_ca_file.as_deref(), Arc::clone(&provider))?;
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| config_error("h3 TLS versions", error))?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(certificates);
    tls.alpn_protocols = vec![ALPN_H3.to_vec()];
    if options.client_ca_file.is_some() {
        tls.send_tls13_tickets = 0;
    }
    let quic =
        QuicServerConfig::try_from(tls).map_err(|error| config_error("h3 QUIC TLS", error))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic));
    let mut transport = options.quic.transport()?;
    transport
        .max_concurrent_bidi_streams(options.max_concurrent_streams.get().into())
        .max_concurrent_uni_streams(MAX_CONCURRENT_UNI_STREAMS.into());
    config.transport_config(Arc::new(transport));
    Ok(config)
}

pub(super) fn bind(
    options: &ServerOptions,
    certificates: Arc<Certificates>,
) -> Result<quinn::Endpoint, Error> {
    let server = server_config(options, certificates)?;
    let endpoint = options.quic.endpoint()?;
    UdpSocket::bind(options.address)
        .and_then(|socket| {
            let runtime = quinn::default_runtime()
                .ok_or_else(|| std::io::Error::other("no async runtime found"))?;
            quinn::Endpoint::new(endpoint, Some(server), socket, runtime)
        })
        .map_err(|error| Error::caused(Kind::Failed, "bind h3 server", error))
}
