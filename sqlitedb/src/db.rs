use std::fmt;
use std::fs::{self, File};
use std::marker::PhantomData;
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, Transaction};
use tokio::time::timeout_at;

use crate::gate::{Gate, Permit, Priority};
use crate::maintenance::Background;
use crate::migrate::{self, Migration};
use crate::readers::Readers;
use crate::writer::{WriteError, WriteOptions, Writer};
use crate::{DbPath, Error, Options, connect, files};

#[cfg(test)]
mod tests;

pub const OPTIMIZE_OPEN_SQL: &str = include_str!("../queries/optimize_open.sql");
pub const OPTIMIZE_SQL: &str = include_str!("../queries/optimize.sql");

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Owner {}
    impl Sealed for super::Attached {}
}

pub trait Role: sealed::Sealed + Send + Sync {}

#[expect(clippy::empty_enums, reason = "uninhabited type-state marker")]
#[derive(Debug)]
pub enum Owner {}

#[expect(clippy::empty_enums, reason = "uninhabited type-state marker")]
#[derive(Debug)]
pub enum Attached {}

impl Role for Owner {}
impl Role for Attached {}

pub struct Db<R: Role = Owner> {
    inner: Arc<Inner>,
    background: Mutex<Option<Background>>,
    _role: PhantomData<R>,
}

pub struct Inner {
    path: DbPath,
    options: Options,
    gate: Arc<Gate>,
    writer: Writer,
    readers: Readers,
    owner_lock: Mutex<Option<File>>,
    closed: AtomicBool,
}

impl<R: Role> fmt::Debug for Db<R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Db")
            .field("path", &self.inner.path)
            .field("closed", &self.inner.closed.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl Db<Owner> {
    pub async fn open(path: DbPath, options: Options) -> Result<Self, Error> {
        options.validate()?;
        let inner = Arc::new(blocking(move || Inner::own(path, options)).await??);
        inner
            .exclusive(Priority::Normal, |writer| {
                writer.optimize(OPTIMIZE_OPEN_SQL)
            })
            .await?;
        Ok(Self::start(inner, true))
    }

    pub async fn migrate(&self, migrations: &[Migration]) -> Result<(), Error> {
        migrate::validate(migrations)?;
        let migrations = migrations.to_vec();
        self.inner
            .exclusive(Priority::Normal, move |writer| {
                writer.with_connection(|connection| migrate::apply(connection, &migrations))?;
                writer.optimize(OPTIMIZE_SQL)
            })
            .await
    }
}

impl Db<Attached> {
    pub async fn attach(path: DbPath, options: Options) -> Result<Self, Error> {
        options.validate()?;
        let inner = Arc::new(blocking(move || Inner::attach(path, options)).await??);
        Ok(Self::start(inner, false))
    }
}

impl<R: Role> Db<R> {
    pub fn path(&self) -> &DbPath {
        &self.inner.path
    }

    pub fn options(&self) -> &Options {
        &self.inner.options
    }

    pub async fn write<T, E, F>(&self, options: WriteOptions, apply: F) -> Result<T, WriteError<E>>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: Send + 'static,
    {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(WriteError::NotStarted(Error::Closed));
        }
        let permit = self.admit(options).await.map_err(WriteError::NotStarted)?;
        let inner = Arc::clone(&self.inner);
        blocking(move || {
            let outcome = inner.writer.transact(options.deadline, apply);
            drop(permit);
            outcome
        })
        .await
        .map_err(WriteError::NotStarted)?
    }

    pub async fn read<T, E, F>(&self, read: F) -> Result<T, E>
    where
        F: FnOnce(&Connection) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<Error> + Send + 'static,
    {
        let permit = self.inner.readers.admit().await?;
        let inner = Arc::clone(&self.inner);
        blocking(move || {
            let outcome = inner.readers.run(read);
            drop(permit);
            outcome
        })
        .await?
    }

    pub async fn checkpoint(&self) -> Result<(), Error> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        self.inner
            .exclusive(Priority::Normal, Writer::checkpoint_passive)
            .await
    }

    pub async fn close(&self) -> Result<(), Error> {
        if self.inner.closed.swap(true, Ordering::AcqRel) {
            return Err(Error::Closed);
        }
        self.inner.readers.refuse();
        let background = self
            .background
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let inner = Arc::clone(&self.inner);
        joined(tokio::spawn(async move {
            if let Some(background) = background {
                background.stop().await;
            }
            let permit = inner.gate.acquire(Priority::High).await;
            blocking(move || {
                let closed = inner.shut();
                drop(permit);
                closed
            })
            .await?
        }))
        .await?
    }

    async fn admit(&self, options: WriteOptions) -> Result<Permit, Error> {
        let acquire = self.inner.gate.acquire(options.priority);
        match options.deadline {
            None => Ok(acquire.await),
            Some(deadline) => timeout_at(deadline, acquire)
                .await
                .map_err(|_| Error::Deadline),
        }
    }

    fn start(inner: Arc<Inner>, owner: bool) -> Self {
        let background = Background::start(&inner, owner);
        Self {
            inner,
            background: Mutex::new(Some(background)),
            _role: PhantomData,
        }
    }
}

impl<R: Role> Drop for Db<R> {
    fn drop(&mut self) {
        if let Some(background) = self
            .background
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            background.abort();
        }
    }
}

impl Inner {
    fn own(path: DbPath, options: Options) -> Result<Self, Error> {
        files::private_directory(path.directory())?;
        let lock = files::lock(&path.sibling(".lock"))?;
        Self::connect(path, options, Some(lock))
    }

    fn attach(path: DbPath, options: Options) -> Result<Self, Error> {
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

    fn shut(&self) -> Result<(), Error> {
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

async fn joined<T>(task: tokio::task::JoinHandle<T>) -> Result<T, Error> {
    match task.await {
        Ok(value) => Ok(value),
        Err(error) => match error.try_into_panic() {
            Ok(payload) => panic::resume_unwind(payload),
            Err(_) => Err(Error::Shutdown),
        },
    }
}
