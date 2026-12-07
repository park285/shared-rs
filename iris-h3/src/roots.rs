#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::{PemObject, SectionKind};

use crate::error::{Error, Kind, Source};

const BEGIN: &[u8] = b"-----BEGIN CERTIFICATE-----";
const END: &[u8] = b"-----END CERTIFICATE-----";

fn trim_space(bytes: &[u8]) -> &[u8] {
    let space = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = bytes
        .iter()
        .position(|byte| !space(byte))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !space(byte))
        .map_or(start, |index| index + 1);
    &bytes[start..end]
}

fn invalid(reason: &str) -> Error {
    Error::new(Kind::Config, format!("parse H3 CA cert file: {reason}"))
}

fn caused(reason: &str, error: impl Into<Source>) -> Error {
    Error::caused(
        Kind::Config,
        &format!("parse H3 CA cert file: {reason}"),
        error,
    )
}

#[derive(Clone, Debug)]
pub enum TrustAnchors {
    WebPki(Arc<RootCertStore>),
    PinnedLeaves {
        roots: Arc<RootCertStore>,
        leaves: Vec<CertificateDer<'static>>,
    },
}

impl TrustAnchors {
    pub const fn webpki(roots: Arc<RootCertStore>) -> Self {
        Self::WebPki(roots)
    }

    pub fn from_der(certificates: &[CertificateDer<'static>]) -> Result<Self, Error> {
        let store = validated_store(certificates)?;
        Ok(Self::WebPki(Arc::new(store)))
    }

    pub fn pinned_leaves_from_der(
        certificates: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        let store = validated_pinned_store(&certificates)?;
        Ok(Self::PinnedLeaves {
            roots: Arc::new(store),
            leaves: certificates,
        })
    }

    pub const fn store(&self) -> &Arc<RootCertStore> {
        match self {
            Self::WebPki(roots) | Self::PinnedLeaves { roots, .. } => roots,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::WebPki(roots) => roots.len(),
            Self::PinnedLeaves { roots, leaves } => {
                if leaves.is_empty() {
                    roots.len()
                } else {
                    leaves.len()
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl From<Arc<RootCertStore>> for TrustAnchors {
    fn from(store: Arc<RootCertStore>) -> Self {
        Self::WebPki(store)
    }
}

fn validated_store(certificates: &[CertificateDer<'static>]) -> Result<RootCertStore, Error> {
    if certificates.is_empty() {
        return Err(Error::new(Kind::Config, "no CA certificate"));
    }
    ca_store(certificates)
        .map_err(|error| Error::caused(Kind::Config, "invalid CA certificate", error))
}

fn validated_pinned_store(
    certificates: &[CertificateDer<'static>],
) -> Result<RootCertStore, Error> {
    if certificates.is_empty() {
        return Err(Error::new(Kind::Config, "no CA certificate"));
    }
    pinned_ca_store(certificates)
        .map_err(|error| Error::caused(Kind::Config, "invalid CA certificate", error))
}

fn is_ca_certificate(certificate: &CertificateDer<'static>) -> Result<bool, rustls::Error> {
    let (_, parsed) = x509_parser::parse_x509_certificate(certificate)
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
    let constraints = parsed
        .basic_constraints()
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
    let key_usage = parsed
        .key_usage()
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
    Ok(constraints.is_some_and(|extension| extension.value.ca)
        && key_usage.is_none_or(|extension| extension.value.key_cert_sign()))
}

fn ca_store(certificates: &[CertificateDer<'static>]) -> Result<RootCertStore, rustls::Error> {
    let mut store = RootCertStore::empty();
    for certificate in certificates {
        store.add(certificate.clone())?;
        if !is_ca_certificate(certificate)? {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::InvalidPurpose,
            ));
        }
    }
    Ok(store)
}

fn pinned_ca_store(
    certificates: &[CertificateDer<'static>],
) -> Result<RootCertStore, rustls::Error> {
    let mut ca_store = RootCertStore::empty();
    let mut validated = RootCertStore::empty();
    for certificate in certificates {
        validated.add(certificate.clone())?;
        if is_ca_certificate(certificate)? {
            ca_store.add(certificate.clone())?;
        }
    }
    Ok(ca_store)
}

struct Framed {
    text: Vec<u8>,
    blocks: usize,
}

fn frame(pem_bytes: &[u8]) -> Result<Framed, Error> {
    let mut text = Vec::with_capacity(pem_bytes.len());
    let mut blocks = 0;
    let mut inside = false;
    for line in pem_bytes.split(|byte| *byte == b'\n').map(trim_space) {
        text.extend_from_slice(line);
        text.push(b'\n');
        match (inside, line) {
            (false, BEGIN) => {
                inside = true;
                blocks += 1;
            }
            (false, []) => {}
            (false, _) => return Err(invalid("non-PEM data")),
            (true, END) => inside = false,
            (true, _) if line.starts_with(b"-----") || line.contains(&b':') => {
                return Err(invalid("unexpected PEM block"));
            }
            (true, _) => {}
        }
    }
    if inside {
        return Err(invalid("malformed PEM block"));
    }
    Ok(Framed { text, blocks })
}

fn parse_pem_certificates(pem_bytes: &[u8]) -> Result<Vec<CertificateDer<'static>>, Error> {
    let framed = frame(pem_bytes)?;
    let mut certificates = Vec::with_capacity(framed.blocks);
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(&framed.text) {
        let (kind, der) = section.map_err(|error| caused("malformed PEM block", error))?;
        if kind != SectionKind::Certificate {
            return Err(invalid("unexpected PEM block"));
        }
        certificates.push(CertificateDer::from(der));
    }
    if certificates.len() != framed.blocks {
        return Err(invalid("malformed PEM block"));
    }
    if certificates.is_empty() {
        return Err(invalid("no PEM certificate"));
    }
    Ok(certificates)
}

pub fn load_trust_anchors(path: &Path) -> Result<TrustAnchors, Error> {
    let pem = crate::pemfile::read(path)
        .map_err(|error| Error::caused(Kind::Config, "read H3 CA cert file", error))?;
    parse_trust_anchors(&pem)
}

pub fn parse_trust_anchors(pem_bytes: &[u8]) -> Result<TrustAnchors, Error> {
    let certificates = parse_pem_certificates(pem_bytes)?;
    let roots = ca_store(&certificates).map_err(|error| caused("invalid certificate", error))?;
    Ok(TrustAnchors::WebPki(Arc::new(roots)))
}

pub fn load_pinned_trust_anchors(path: &Path) -> Result<TrustAnchors, Error> {
    let pem = crate::pemfile::read(path)
        .map_err(|error| Error::caused(Kind::Config, "read H3 CA cert file", error))?;
    parse_pinned_trust_anchors(&pem)
}

pub fn parse_pinned_trust_anchors(pem_bytes: &[u8]) -> Result<TrustAnchors, Error> {
    let certificates = parse_pem_certificates(pem_bytes)?;
    let ca_store =
        pinned_ca_store(&certificates).map_err(|error| caused("invalid certificate", error))?;
    Ok(TrustAnchors::PinnedLeaves {
        roots: Arc::new(ca_store),
        leaves: certificates,
    })
}
