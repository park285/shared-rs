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

    pub fn from_der(certificates: Vec<CertificateDer<'static>>) -> Result<Self, Error> {
        if certificates.is_empty() {
            return Err(Error::new(Kind::Config, "no CA certificate"));
        }
        let store = store(&certificates)
            .map_err(|error| Error::caused(Kind::Config, "invalid CA certificate", error))?;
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
        self.store().len()
    }

    pub fn is_empty(&self) -> bool {
        self.store().is_empty()
    }
}

impl From<Arc<RootCertStore>> for TrustAnchors {
    fn from(store: Arc<RootCertStore>) -> Self {
        Self::WebPki(store)
    }
}

fn store(certificates: &[CertificateDer<'static>]) -> Result<RootCertStore, rustls::Error> {
    let mut store = RootCertStore::empty();
    for certificate in certificates {
        store.add(certificate.clone())?;
    }
    Ok(store)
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

pub fn load_trust_anchors(path: &Path) -> Result<TrustAnchors, Error> {
    let pem = crate::pemfile::read(path)
        .map_err(|error| Error::caused(Kind::Config, "read H3 CA cert file", error))?;
    parse_trust_anchors(&pem)
}

pub fn parse_trust_anchors(pem_bytes: &[u8]) -> Result<TrustAnchors, Error> {
    let framed = frame(pem_bytes)?;
    let mut certificates = Vec::with_capacity(framed.blocks);
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(&framed.text) {
        let (kind, der) = section.map_err(|error| caused("malformed PEM block", error))?;
        if kind != SectionKind::Certificate {
            return Err(invalid("unexpected PEM block"));
        }
        certificates.push(CertificateDer::from(der));
    }
    let store = store(&certificates).map_err(|error| caused("invalid certificate", error))?;
    if certificates.len() != framed.blocks {
        return Err(invalid("malformed PEM block"));
    }
    if store.is_empty() {
        return Err(invalid("no PEM certificate"));
    }
    Ok(TrustAnchors::PinnedLeaves {
        roots: Arc::new(store),
        leaves: certificates,
    })
}
