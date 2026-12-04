use std::mem;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::{Error, Options, connect};

struct Idle {
    connection: Connection,
    since: Instant,
}

pub struct Readers {
    options: Options,
    size: usize,
    permits: Arc<Semaphore>,
    idle: Mutex<Vec<Idle>>,
}

impl Readers {
    pub fn new(options: Options, connection: Connection) -> Self {
        let size = options.read_connections;
        Self {
            options,
            size,
            permits: Arc::new(Semaphore::new(size)),
            idle: Mutex::new(vec![Idle::new(connection)]),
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
        let connection = self.take()?;
        let result = read(&connection);
        self.give_back(connection);
        result
    }

    pub fn close(&self) -> usize {
        self.permits.close();
        let idle = mem::take(&mut *self.lock());
        drop(idle);
        self.size - self.permits.available_permits()
    }

    pub fn sweep(&self, max_idle: Duration) {
        let expired: Vec<Idle> = {
            let mut idle = self.lock();
            let (expired, kept) = mem::take(&mut *idle)
                .into_iter()
                .partition(|entry| entry.since.elapsed() >= max_idle);
            *idle = kept;
            expired
        };
        drop(expired);
    }

    fn take(&self) -> Result<Connection, Error> {
        let idle = self.lock().pop();
        idle.map_or_else(
            || connect::reader(&self.options),
            |idle| Ok(idle.connection),
        )
    }

    fn give_back(&self, connection: Connection) {
        if !connection.is_autocommit() {
            return;
        }
        let mut idle = self.lock();
        if !self.permits.is_closed() {
            idle.push(Idle::new(connection));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Idle>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn open_count(&self) -> usize {
        self.lock().len() + self.size - self.permits.available_permits()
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
