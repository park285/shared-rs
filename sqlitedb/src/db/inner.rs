use std::fs::{self, File};
use std::panic;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use crate::gate::{Gate, Priority};
use crate::readers::Readers;
use crate::writer::Writer;
use crate::{connect, error::Error, files, options::Options, path::DbPath};

pub struct Inner {
    pub(super) path: DbPath,
    options: Options,
    pub(super) gate: Arc<Gate>,
    pub(super) writer: Writer,
    pub(super) readers: Readers,
    owner_lock: Mutex<Option<File>>,
    pub(super) closed: AtomicBool,
}

impl Inner {
    pub(super) fn own(path: DbPath, options: Options) -> Result<Self, Error> {
        files::private_directory(path.directory())?;
        let lock = files::lock(&path.sibling(".lock"))?;
        Self::connect(path, options, Some(lock))
    }

    pub(super) fn attach(path: DbPath, options: Options) -> Result<Self, Error> {
        fs::metadata(path.as_path()).map_err(Error::io("attach"))?;
        Self::connect(path, options, None)
    }

    fn connect(path: DbPath, options: Options, owner_lock: Option<File>) -> Result<Self, Error> {
        let create = owner_lock.is_some();
        let writer = Writer::new(
            path.clone(),
            options.clone(),
            connect::writer(&path, &options, create)?,
        )?;
        let readers = Readers::new(
            path.clone(),
            options.clone(),
            connect::reader(&path, &options)?,
        );
        Ok(Self {
            path,
            options,
            gate: Arc::default(),
            writer,
            readers,
            owner_lock: Mutex::new(owner_lock),
            closed: AtomicBool::new(false),
        })
    }

    pub const fn options(&self) -> &Options {
        &self.options
    }

    pub async fn exclusive<T, F>(self: &Arc<Self>, priority: Priority, task: F) -> Result<T, Error>
    where
        F: FnOnce(&Writer) -> Result<T, Error> + Send + 'static,
        T: Send + 'static,
    {
        let permit = self.gate.acquire(priority).await;
        let inner = Arc::clone(self);
        blocking(move || {
            let outcome = task(&inner.writer);
            drop(permit);
            outcome
        })
        .await?
    }

    pub fn sweep(&self) {
        let max_idle = self.options.connection_max_idle;
        self.writer.sweep(max_idle);
        self.readers.sweep(max_idle);
    }

    pub(super) fn shut(&self) -> Result<(), Error> {
        let readers_in_use = self.readers.close();
        let owner_lock = self
            .owner_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let closed = self.writer.close(owner_lock.is_some(), readers_in_use);
        drop(owner_lock);
        closed
    }
}

pub async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Error> {
    joined(tokio::task::spawn_blocking(task)).await
}

pub(super) async fn joined<T>(task: tokio::task::JoinHandle<T>) -> Result<T, Error> {
    match task.await {
        Ok(value) => Ok(value),
        Err(error) => match error.try_into_panic() {
            Ok(payload) => panic::resume_unwind(payload),
            Err(_) => Err(Error::Shutdown),
        },
    }
}
