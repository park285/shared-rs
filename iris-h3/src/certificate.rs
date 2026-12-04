#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};

use crate::error::{Error, Kind};
use crate::pemfile;

pub const DEFAULT_RELOAD_INTERVAL: Duration = Duration::from_secs(30);

fn invalid(context: &str, error: impl std::fmt::Display) -> Error {
    Error::new(Kind::Config, format!("{context}: {error}"))
}

fn certified_key(cert_file: &Path, key_file: &Path) -> Result<CertifiedKey, Error> {
    let cert_pem = pemfile::read(cert_file)
        .map_err(|error| Error::caused(Kind::Config, "read h3 certificate file", error))?;
    let key_pem = pemfile::read(key_file)
        .map_err(|error| Error::caused(Kind::Config, "read h3 key file", error))?;
    let parse = |error| invalid("parse h3 certificate pair", error);
    let chain = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(parse)?;
    if chain.is_empty() {
        return Err(invalid("parse h3 certificate pair", "no certificate"));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_pem).map_err(parse)?;
    let provider = rustls::crypto::ring::default_provider();
    let certified = CertifiedKey::from_der(chain, key, &provider)
        .map_err(|error| invalid("parse h3 certificate pair", error))?;
    certified
        .keys_match()
        .map_err(|error| invalid("parse h3 certificate pair", error))?;
    Ok(certified)
}

#[derive(Debug)]
pub struct Certificates {
    cert_file: PathBuf,
    key_file: PathBuf,
    current: RwLock<Arc<CertifiedKey>>,
    failure: Mutex<Option<String>>,
}

impl Certificates {
    pub fn load(cert_file: &Path, key_file: &Path) -> Result<Self, Error> {
        let current = certified_key(cert_file, key_file)?;
        Ok(Self {
            cert_file: cert_file.to_owned(),
            key_file: key_file.to_owned(),
            current: RwLock::new(Arc::new(current)),
            failure: Mutex::new(None),
        })
    }

    fn reload(&self) {
        let outcome = certified_key(&self.cert_file, &self.key_file);
        let mut failure = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(fresh) => {
                *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(fresh);
                *failure = None;
            }
            Err(error) => {
                let message = error.to_string();
                if failure.as_deref() != Some(message.as_str()) {
                    tracing::warn!(
                        error = %message,
                        "h3 certificate reload failed; using previous certificate"
                    );
                    *failure = Some(message);
                }
            }
        }
    }

    pub async fn run(self: Arc<Self>, interval: Duration) {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let certificates = Arc::clone(&self);
            match tokio::task::spawn_blocking(move || certificates.reload()).await {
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
