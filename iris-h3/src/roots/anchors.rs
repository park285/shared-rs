use std::sync::Arc;

use rustls::RootCertStore;
use rustls_pki_types::CertificateDer;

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
