use std::fmt;
use std::sync::Arc;

use rustls_pki_types::CertificateDer;

use super::quic::Pending;
use crate::certificate::Certificates;
use crate::error::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerActivity {
    pub connections: usize,
    pub rejected_heads: u64,
    pub timed_out_writes: u64,
}

#[derive(Clone)]
pub struct ServerHandle {
    certificates: Arc<Certificates>,
    pending: Arc<Pending>,
}

impl fmt::Debug for ServerHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerHandle")
            .field("activity", &self.activity())
            .finish_non_exhaustive()
    }
}

impl ServerHandle {
    pub(super) const fn new(certificates: Arc<Certificates>, pending: Arc<Pending>) -> Self {
        Self {
            certificates,
            pending,
        }
    }

    pub fn reload_certificates(&self) -> Result<(), Error> {
        self.certificates.reload()
    }

    pub fn leaf_certificate(&self) -> CertificateDer<'static> {
        self.certificates.leaf()
    }

    pub fn activity(&self) -> ServerActivity {
        self.pending.activity()
    }
}
