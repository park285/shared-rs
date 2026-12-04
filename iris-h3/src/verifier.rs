#[cfg(test)]
mod tests;

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

use crate::roots::Roots;

#[derive(Debug)]
pub struct Verifier {
    webpki: Arc<WebPkiServerVerifier>,
    listed: Vec<CertificateDer<'static>>,
}

impl Verifier {
    pub fn new(
        roots: &Roots,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Self, rustls::client::VerifierBuilderError> {
        let webpki =
            WebPkiServerVerifier::builder_with_provider(Arc::clone(&roots.store), provider)
                .build()?;
        Ok(Self {
            webpki,
            listed: roots.certificates.clone(),
        })
    }
}

const fn invalid(error: CertificateError) -> rustls::Error {
    rustls::Error::InvalidCertificate(error)
}

fn verify_listed(
    end_entity: &CertificateDer<'_>,
    server_name: &ServerName<'_>,
    now: UnixTime,
) -> Result<ServerCertVerified, rustls::Error> {
    verify_server_name(&ParsedCertificate::try_from(end_entity)?, server_name)?;
    let (_, certificate) = x509_parser::parse_x509_certificate(end_entity)
        .map_err(|_| invalid(CertificateError::BadEncoding))?;
    let at = i64::try_from(now.as_secs()).map_err(|_| invalid(CertificateError::Expired))?;
    let validity = certificate.validity();
    if at < validity.not_before.timestamp() {
        return Err(invalid(CertificateError::NotValidYet));
    }
    if at > validity.not_after.timestamp() {
        return Err(invalid(CertificateError::Expired));
    }
    let usage = certificate
        .extended_key_usage()
        .map_err(|_| invalid(CertificateError::BadEncoding))?;
    if usage.is_some_and(|usage| !(usage.value.server_auth || usage.value.any)) {
        return Err(invalid(CertificateError::InvalidPurpose));
    }
    Ok(ServerCertVerified::assertion())
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.listed.iter().any(|listed| listed == end_entity) {
            return verify_listed(end_entity, server_name, now);
        }
        self.webpki
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki
            .verify_tls12_signature(message, certificate, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki
            .verify_tls13_signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}
