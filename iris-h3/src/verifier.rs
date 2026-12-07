#[cfg(test)]
mod tests;

use std::sync::Arc;

use rustls::RootCertStore;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use x509_parser::oid_registry::{
    OID_X509_EXT_BASIC_CONSTRAINTS, OID_X509_EXT_EXTENDED_KEY_USAGE, OID_X509_EXT_KEY_USAGE,
    OID_X509_EXT_SUBJECT_ALT_NAME,
};
use x509_parser::prelude::X509Extension;

#[derive(Debug)]
pub struct Verifier {
    webpki: Option<Arc<WebPkiServerVerifier>>,
    algorithms: WebPkiSupportedAlgorithms,
    listed: Vec<CertificateDer<'static>>,
}

impl Verifier {
    pub fn new(
        roots: Arc<RootCertStore>,
        leaves: Vec<CertificateDer<'static>>,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Self, rustls::client::VerifierBuilderError> {
        if roots.is_empty() && leaves.is_empty() {
            return Err(rustls::client::VerifierBuilderError::NoRootAnchors);
        }
        let algorithms = provider.signature_verification_algorithms;
        let webpki = if roots.is_empty() {
            None
        } else {
            Some(WebPkiServerVerifier::builder_with_provider(roots, provider).build()?)
        };
        Ok(Self {
            webpki,
            algorithms,
            listed: leaves,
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
    let _ = certificate
        .basic_constraints()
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
    let key_usage = certificate
        .key_usage()
        .map_err(|_| invalid(CertificateError::BadEncoding))?;
    if key_usage.is_some_and(|usage| !usage.value.digital_signature()) {
        return Err(invalid(CertificateError::InvalidPurpose));
    }
    if certificate
        .extensions()
        .iter()
        .any(|ext| ext.critical && !supported_critical_extension(ext))
    {
        return Err(invalid(CertificateError::UnhandledCriticalExtension));
    }
    Ok(ServerCertVerified::assertion())
}

fn supported_critical_extension(extension: &X509Extension<'_>) -> bool {
    extension.oid == OID_X509_EXT_BASIC_CONSTRAINTS
        || extension.oid == OID_X509_EXT_KEY_USAGE
        || extension.oid == OID_X509_EXT_EXTENDED_KEY_USAGE
        || extension.oid == OID_X509_EXT_SUBJECT_ALT_NAME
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
        self.webpki.as_ref().map_or_else(
            || Err(invalid(CertificateError::UnknownIssuer)),
            |webpki| {
                webpki.verify_server_cert(
                    end_entity,
                    intermediates,
                    server_name,
                    ocsp_response,
                    now,
                )
            },
        )
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
