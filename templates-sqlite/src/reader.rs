use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, Weak};
use std::time::Duration;

use templates::Contract;
use tokio::sync::Mutex;
use tokio::task::spawn_blocking;

use crate::distribution::Document;
use crate::{error::Error, snapshot::Snapshot};

#[derive(Clone, Debug)]
pub struct TemplateReader {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    directory: PathBuf,
    contract: Contract,
    active: RwLock<Arc<Snapshot>>,
    refresh: Mutex<()>,
    failures: AtomicU64,
}

impl TemplateReader {
    pub async fn open(directory: &Path, contract: Contract) -> Result<Self, Error> {
        if !directory.is_absolute() {
            return Err(Error::SnapshotDirectory);
        }
        let directory = directory.to_path_buf();
        let inner = spawn_blocking(move || {
            let doc = Document::load(&directory)?;
            let active = Snapshot {
                generation: doc.generation,
                catalog: Arc::new(contract.validate(doc.bundle)?),
            };
            Ok::<_, Error>(Arc::new(Inner {
                directory,
                contract,
                active: RwLock::new(Arc::new(active)),
                refresh: Mutex::new(()),
                failures: AtomicU64::new(0),
            }))
        })
        .await??;
        tokio::spawn(Self::monitor(Arc::downgrade(&inner)));
        Ok(Self { inner })
    }

    async fn monitor(weak: Weak<Inner>) {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Some(inner) = weak.upgrade() else { break };
            let _ = Self { inner }.refresh().await;
        }
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(
            &self
                .inner
                .active
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    pub fn refresh_failures(&self) -> u64 {
        self.inner.failures.load(Ordering::Relaxed)
    }

    pub async fn refresh(&self) -> Result<i64, Error> {
        let _guard = self.inner.refresh.lock().await;
        let inner = Arc::clone(&self.inner);
        let current = self.snapshot();
        let result = spawn_blocking(move || inner.load(current)).await?;
        let next = result.inspect_err(|_| {
            self.inner.failures.fetch_add(1, Ordering::Relaxed);
        })?;
        let generation = next.generation;
        let old = std::mem::replace(
            &mut *self
                .inner
                .active
                .write()
                .unwrap_or_else(PoisonError::into_inner),
            next,
        );
        drop(old);
        Ok(generation)
    }
}

impl Inner {
    fn load(&self, current: Arc<Snapshot>) -> Result<Arc<Snapshot>, Error> {
        let doc = Document::load(&self.directory)?;
        if doc.generation < current.generation {
            return Err(Error::Conflict {
                expected: current.generation,
                actual: doc.generation,
            });
        }
        if doc.matches(&current)? {
            return Ok(current);
        }
        Ok(Arc::new(Snapshot {
            generation: doc.generation,
            catalog: Arc::new(self.contract.validate(doc.bundle)?),
        }))
    }
}
