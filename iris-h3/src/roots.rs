#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::{PemObject, SectionKind};

use crate::error::{Error, Kind};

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

fn invalid(reason: impl std::fmt::Display) -> Error {
    Error::new(Kind::Config, format!("parse H3 CA cert file: {reason}"))
}

#[derive(Debug)]
pub struct Roots {
    pub(crate) store: Arc<RootCertStore>,
    pub(crate) certificates: Vec<CertificateDer<'static>>,
}

impl Roots {
    pub fn len(&self) -> usize {
        self.store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.store.is_empty()
    }
}

impl From<Arc<RootCertStore>> for Roots {
    fn from(store: Arc<RootCertStore>) -> Self {
        Self {
            store,
            certificates: Vec::new(),
        }
    }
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

pub fn load_roots(path: &Path) -> Result<Roots, Error> {
    let pem = crate::pemfile::read(path)
        .map_err(|error| Error::new(Kind::Config, format!("read H3 CA cert file: {error}")))?;
    parse_roots(&pem)
}

pub fn parse_roots(pem_bytes: &[u8]) -> Result<Roots, Error> {
    let framed = frame(pem_bytes)?;
    let mut roots = RootCertStore::empty();
    let mut certificates = Vec::with_capacity(framed.blocks);
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(&framed.text) {
        let (kind, der) =
            section.map_err(|error| invalid(format!("malformed PEM block: {error}")))?;
        if kind != SectionKind::Certificate {
            return Err(invalid("unexpected PEM block"));
        }
        let certificate = CertificateDer::from(der);
        roots
            .add(certificate.clone())
            .map_err(|error| invalid(format!("invalid certificate: {error}")))?;
        certificates.push(certificate);
    }
    if certificates.len() != framed.blocks {
        return Err(invalid("malformed PEM block"));
    }
    if roots.is_empty() {
        return Err(invalid("no PEM certificate"));
    }
    Ok(Roots {
        store: Arc::new(roots),
        certificates,
    })
}
