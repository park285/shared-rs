use std::mem::{self, DropGuard};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::{DbPath, Error, Options, connect};

struct Idle {
    connection: Connection,
    since: Instant,
}

struct Pool {
    idle: Vec<Idle>,
    leased: usize,
}

pub struct Readers {
    path: DbPath,
    options: Options,
    permits: Arc<Semaphore>,
    pool: Mutex<Pool>,
}

impl Readers {
    pub fn new(path: DbPath, options: Options, connection: Connection) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(options.read_connections)),
            path,
            options,
            pool: Mutex::new(Pool {
                idle: vec![Idle::new(connection)],
                leased: 0,
            }),
        }
    }

    pub async fn admit(&self) -> Result<OwnedSemaphorePermit, Error> {
        Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| Error::Closed)
    }

    pub fn run<T, E: From<Error>>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let connection = DropGuard::new(self.take()?, |connection| self.give_back(connection));
        read(&connection)
    }

    pub fn refuse(&self) {
        self.permits.close();
    }

    pub fn close(&self) -> usize {
        self.permits.close();
        let mut pool = self.lock();
        let idle = mem::take(&mut pool.idle);
        let leased = pool.leased;
        drop(pool);
        drop(idle);
        leased
    }

    pub fn sweep(&self, max_idle: Duration) {
        let expired: Vec<Idle> = {
            let mut pool = self.lock();
            let (expired, kept) = mem::take(&mut pool.idle)
                .into_iter()
                .partition(|entry| entry.since.elapsed() >= max_idle);
            pool.idle = kept;
            expired
        };
        drop(expired);
    }

    fn take(&self) -> Result<Connection, Error> {
        let idle = {
            let mut pool = self.lock();
            if self.permits.is_closed() {
                return Err(Error::Closed);
            }
            pool.leased += 1;
            pool.idle.pop()
        };
        match idle {
            Some(idle) => Ok(idle.connection),
            None => {
                connect::reader(&self.path, &self.options).inspect_err(|_| self.lock().leased -= 1)
            }
        }
    }

    fn give_back(&self, connection: Connection) {
        let mut pool = self.lock();
        if connection.is_autocommit() && !self.permits.is_closed() {
            pool.idle.push(Idle::new(connection));
            pool.leased -= 1;
            return;
        }
        drop(pool);
        drop(connection);
        self.lock().leased -= 1;
    }

    fn lock(&self) -> MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn open_count(&self) -> usize {
        let pool = self.lock();
        pool.idle.len() + pool.leased
    }
}

impl Idle {
    fn new(connection: Connection) -> Self {
        Self {
            connection,
            since: Instant::now(),
        }
    }
}
