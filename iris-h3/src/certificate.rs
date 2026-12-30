#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::time::Instant;

use crate::error::{Error, Kind, Source};
use crate::pemfile::{self, KeyFileAccess};

pub const DEFAULT_RELOAD_INTERVAL: Duration = Duration::from_secs(30);

fn invalid(context: &str, error: impl Into<Source>) -> Error {
    Error::caused(Kind::Config, context, error)
}

fn certified_key(
    cert_file: &Path,
    key_file: &Path,
    key_file_access: KeyFileAccess,
) -> Result<CertifiedKey, Error> {
    let cert_pem = pemfile::read(cert_file)
        .map_err(|error| Error::caused(Kind::Config, "read h3 certificate file", error))?;
    let key_pem = pemfile::read_key(key_file, key_file_access)
        .map_err(|error| Error::caused(Kind::Config, "read h3 key file", error))?;
    let parse = |error| invalid("parse h3 certificate pair", error);
    let chain = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(parse)?;
    if chain.is_empty() {
        return Err(invalid("parse h3 certificate pair", "no certificate"));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_pem).map_err(parse)?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let certified = CertifiedKey::from_der(chain, key, &provider)
        .map_err(|error| invalid("parse h3 certificate pair", error))?;
    certified
        .keys_match()
        .map_err(|error| invalid("parse h3 certificate pair", error))?;
    Ok(certified)
}

#[derive(Clone, Copy, Debug)]
pub struct Reload {
    pub first: Instant,
    pub interval: Duration,
}

#[derive(Debug)]
pub struct Certificates {
    cert_file: PathBuf,
    key_file: PathBuf,
    key_file_access: KeyFileAccess,
    current: RwLock<Arc<CertifiedKey>>,
    failure: Mutex<Option<String>>,
}

impl Certificates {
    pub fn load(
        cert_file: &Path,
        key_file: &Path,
        key_file_access: KeyFileAccess,
    ) -> Result<Self, Error> {
        let current = certified_key(cert_file, key_file, key_file_access)?;
        Ok(Self {
            cert_file: cert_file.to_owned(),
            key_file: key_file.to_owned(),
            key_file_access,
            current: RwLock::new(Arc::new(current)),
            failure: Mutex::new(None),
        })
    }

    fn failure(&self) -> MutexGuard<'_, Option<String>> {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn swap(&self, failure: &mut Option<String>) -> Result<(), Error> {
        let fresh = certified_key(&self.cert_file, &self.key_file, self.key_file_access)?;
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(fresh);
        *failure = None;
        Ok(())
    }

    pub fn reload(&self) -> Result<(), Error> {
        self.swap(&mut self.failure())
    }

    fn reload_periodically(&self) {
        let mut failure = self.failure();
        let Err(error) = self.swap(&mut failure) else {
            return;
        };
        let message = error.to_string();
        if failure.as_deref() != Some(message.as_str()) {
            tracing::warn!(
                error = %message,
                "h3 certificate reload failed; using previous certificate"
            );
            *failure = Some(message);
        }
    }

    pub fn leaf(&self) -> CertificateDer<'static> {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .cert[0]
            .clone()
    }

    pub async fn run(self: Arc<Self>, reload: Reload) {
        let mut ticker = tokio::time::interval_at(reload.first, reload.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let certificates = Arc::clone(&self);
            match tokio::task::spawn_blocking(move || certificates.reload_periodically()).await {
                Ok(()) => {}
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Err(_) => return,
            }
        }
    }
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(
            &self.current.read().unwrap_or_else(PoisonError::into_inner),
        ))
    }
}
