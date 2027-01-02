use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, Transaction};
use tokio::time::timeout_at;

use self::inner::{Inner, blocking, joined};
use crate::gate::{Permit, Priority};
use crate::maintenance::{Background, OPTIMIZE_SQL};
use crate::migrate::{self, Migration};
use crate::writer::{WriteError, WriteOptions, Writer};
use crate::{error::Error, options::Options, path::DbPath};

pub mod inner;

#[cfg(test)]
mod tests;

pub const OPTIMIZE_OPEN_SQL: &str = include_str!("../queries/optimize_open.sql");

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
        self.inner.options()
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
