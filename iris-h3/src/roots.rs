#[cfg(feature = "x509")]
mod pem;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use rustls::RootCertStore;
#[cfg(feature = "x509")]
use rustls_pki_types::CertificateDer;

#[cfg(feature = "x509")]
use self::pem::validated_store;
#[cfg(feature = "x509")]
pub use self::pem::{
    load_pinned_trust_anchors, load_trust_anchors, parse_pinned_trust_anchors, parse_trust_anchors,
};
#[cfg(feature = "x509")]
use crate::error::Error;

#[derive(Clone, Debug)]
pub enum TrustAnchors {
    WebPki(Arc<RootCertStore>),
    #[cfg(feature = "x509")]
    PinnedLeaves {
        roots: Arc<RootCertStore>,
        leaves: Vec<CertificateDer<'static>>,
    },
}

impl TrustAnchors {
    pub const fn webpki(roots: Arc<RootCertStore>) -> Self {
        Self::WebPki(roots)
    }

    #[cfg(feature = "x509")]
    pub fn from_der(certificates: &[CertificateDer<'static>]) -> Result<Self, Error> {
        let store = validated_store(certificates, false)?;
        Ok(Self::WebPki(Arc::new(store)))
    }

    #[cfg(feature = "x509")]
    pub fn pinned_leaves_from_der(
        certificates: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        let store = validated_store(&certificates, true)?;
        Ok(Self::PinnedLeaves {
            roots: Arc::new(store),
            leaves: certificates,
        })
    }

    pub const fn store(&self) -> &Arc<RootCertStore> {
        match self {
            Self::WebPki(roots) => roots,
            #[cfg(feature = "x509")]
            Self::PinnedLeaves { roots, .. } => roots,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::WebPki(roots) => roots.len(),
            #[cfg(feature = "x509")]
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
