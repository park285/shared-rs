use std::fmt;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use rusqlite::{Connection, Transaction, TransactionBehavior};
use tokio::time::Instant;

use crate::gate::Priority;
use crate::{Error, Options, connect};

const NO_BUSY_WAIT_SQL: &str = include_str!("../queries/no_busy_wait.sql");
const WAL_CHECKPOINT_SQL: &str = include_str!("../queries/wal_checkpoint.sql");
const WAL_CHECKPOINT_PASSIVE_SQL: &str = include_str!("../queries/wal_checkpoint_passive.sql");
const PROGRESS_STEPS: i32 = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteOptions {
    pub priority: Priority,
    pub deadline: Option<Instant>,
}

#[derive(Debug)]
pub enum WriteError<E> {
    NotStarted(Error),
    Aborted(E),
    Expired,
    CommitUnknown(rusqlite::Error),
}

impl<E: fmt::Display> fmt::Display for WriteError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStarted(error) => write!(formatter, "{error}"),
            Self::Aborted(error) => write!(formatter, "sqlitedb: write rolled back: {error}"),
            Self::Expired => {
                formatter.write_str("sqlitedb: write rolled back: deadline passed before commit")
            }
            Self::CommitUnknown(error) => {
                write!(
                    formatter,
                    "sqlitedb: commit failed, outcome unknown: {error}"
                )
            }
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for WriteError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotStarted(error) => Some(error),
            Self::Aborted(error) => Some(error),
            Self::Expired => None,
            Self::CommitUnknown(error) => Some(error),
        }
    }
}

enum Slot {
    Empty,
    Idle {
        connection: Connection,
        since: Instant,
    },
    Closed,
}

pub struct Writer {
    options: Options,
    create: bool,
    slot: Mutex<Slot>,
}

impl Writer {
    pub fn new(options: Options, create: bool, connection: Connection) -> Self {
        Self {
            options,
            create,
            slot: Mutex::new(Slot::idle(connection)),
        }
    }

    pub fn transact<T, E, F>(&self, deadline: Option<Instant>, apply: F) -> Result<T, WriteError<E>>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, E>,
    {
        let budget = Budget::new(deadline, self.options.busy_timeout);
        if budget.expired() {
            return Err(WriteError::NotStarted(Error::Deadline));
        }
        let mut connection = self.take().map_err(WriteError::NotStarted)?;
        let settled = match budget.arm(&mut connection) {
            Ok(()) => run(&mut connection, &budget, apply),
            Err(error) => Settled::discard(WriteError::NotStarted(error)),
        };
        if settled.reusable {
            match budget.disarm(&mut connection) {
                Ok(()) => self.give_back(connection),
                Err(error) => tracing::warn!(%error, "sqlitedb: discarding the writer connection"),
            }
        }
        settled.outcome
    }

    pub fn with_connection<T>(
        &self,
        task: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut connection = self.take()?;
        let result = task(&mut connection);
        if result.is_ok() {
            self.give_back(connection);
        }
        result
    }

    pub fn optimize(&self, sql: &str) -> Result<(), Error> {
        self.with_connection(|connection| {
            connection
                .execute_batch(sql)
                .map_err(Error::sqlite("optimize"))
        })
    }

    pub fn checkpoint_passive(&self) -> Result<(), Error> {
        self.with_connection(|connection| {
            checkpoint(connection, WAL_CHECKPOINT_PASSIVE_SQL)
                .map(|_| ())
                .map_err(Error::sqlite("passive wal checkpoint"))
        })
    }

    pub fn sweep(&self, max_idle: Duration) {
        let mut slot = match self.slot.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        if matches!(&*slot, Slot::Idle { since, .. } if since.elapsed() >= max_idle) {
            let expired = mem::replace(&mut *slot, Slot::Empty);
            drop(slot);
            drop(expired);
        }
    }

    pub fn close(&self, owner: bool, readers_in_use: usize) -> Result<(), Error> {
        let previous = mem::replace(&mut *self.lock(), Slot::Closed);
        let connection = match previous {
            Slot::Idle { connection, .. } => connection,
            Slot::Empty if owner => connect::writer(&self.options, false)?,
            Slot::Empty | Slot::Closed => return Ok(()),
        };
        let checkpointed = if owner {
            truncate(&connection, readers_in_use)
        } else {
            Ok(())
        };
        let closed = connection
            .close()
            .map_err(|(_, error)| Error::sqlite("close writer")(error));
        Error::join([checkpointed, closed])
    }

    fn take(&self) -> Result<Connection, Error> {
        let mut slot = self.lock();
        match mem::replace(&mut *slot, Slot::Empty) {
            Slot::Idle { connection, .. } => Ok(connection),
            Slot::Empty => connect::writer(&self.options, self.create),
            Slot::Closed => {
                *slot = Slot::Closed;
                Err(Error::Closed)
            }
        }
    }

    fn give_back(&self, connection: Connection) {
        let mut slot = self.lock();
        if matches!(*slot, Slot::Empty) {
            *slot = Slot::idle(connection);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        matches!(*self.lock(), Slot::Idle { .. })
    }
}

impl Slot {
    fn idle(connection: Connection) -> Self {
        Self::Idle {
            connection,
            since: Instant::now(),
        }
    }
}

struct Budget {
    deadline: Option<Instant>,
    busy_timeout: Duration,
    running: Arc<AtomicBool>,
}

impl Budget {
    fn new(deadline: Option<Instant>, busy_timeout: Duration) -> Self {
        Self {
            deadline,
            busy_timeout,
            running: Arc::new(AtomicBool::new(true)),
        }
    }

    fn arm(&self, connection: &mut Connection) -> Result<(), Error> {
        let applying = Arc::clone(&self.running);
        connection
            .commit_hook(Some(move || applying.load(Ordering::Acquire)))
            .map_err(Error::sqlite("refuse commits inside the write"))?;
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        let remaining =
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1);
        connection
            .busy_timeout(remaining.min(self.busy_timeout))
            .map_err(Error::sqlite("bound the busy wait"))?;
        let running = Arc::clone(&self.running);
        connection
            .progress_handler(
                PROGRESS_STEPS,
                Some(move || running.load(Ordering::Acquire) && Instant::now() >= deadline),
            )
            .map_err(Error::sqlite("bound statements"))
    }

    fn settle(&self) {
        self.running.store(false, Ordering::Release);
    }

    fn disarm(&self, connection: &mut Connection) -> Result<(), Error> {
        connection
            .commit_hook(None::<fn() -> bool>)
            .map_err(Error::sqlite("allow commits again"))?;
        if self.deadline.is_none() {
            return Ok(());
        }
        connection
            .progress_handler(0, None::<fn() -> bool>)
            .map_err(Error::sqlite("clear the statement bound"))?;
        connection
            .busy_timeout(self.busy_timeout)
            .map_err(Error::sqlite("restore the busy wait"))
    }

    fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn begin_error(&self, source: rusqlite::Error) -> Error {
        if self.expired() {
            Error::Deadline
        } else {
            Error::Sqlite {
                action: "begin",
                source,
            }
        }
    }
}

struct Settled<T, E> {
    outcome: Result<T, WriteError<E>>,
    reusable: bool,
}

impl<T, E> Settled<T, E> {
    const fn keep(outcome: Result<T, WriteError<E>>) -> Self {
        Self {
            outcome,
            reusable: true,
        }
    }

    const fn discard(error: WriteError<E>) -> Self {
        Self {
            outcome: Err(error),
            reusable: false,
        }
    }

    fn rolled_back(error: WriteError<E>, transaction: Transaction<'_>) -> Self {
        Self {
            outcome: Err(error),
            reusable: roll_back(transaction),
        }
    }
}

fn run<T, E, F>(connection: &mut Connection, budget: &Budget, apply: F) -> Settled<T, E>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, E>,
{
    let transaction = match connection.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(transaction) => transaction,
        Err(error) => return Settled::keep(Err(WriteError::NotStarted(budget.begin_error(error)))),
    };
    let applied = apply(&transaction);
    budget.settle();
    match applied {
        Err(error) => Settled::rolled_back(WriteError::Aborted(error), transaction),
        Ok(_) if budget.expired() => Settled::rolled_back(WriteError::Expired, transaction),
        Ok(value) => match transaction.commit() {
            Ok(()) => Settled::keep(Ok(value)),
            Err(error) => Settled::discard(WriteError::CommitUnknown(error)),
        },
    }
}

fn roll_back(transaction: Transaction<'_>) -> bool {
    if transaction.is_autocommit() {
        return true;
    }
    transaction
        .rollback()
        .inspect_err(|error| tracing::warn!(%error, "sqlitedb: rollback failed"))
        .is_ok()
}

fn checkpoint(connection: &Connection, sql: &str) -> rusqlite::Result<(i64, i64, i64)> {
    connection.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
}

fn truncate(connection: &Connection, readers_in_use: usize) -> Result<(), Error> {
    connection
        .execute_batch(NO_BUSY_WAIT_SQL)
        .map_err(Error::sqlite("closing wal checkpoint"))?;
    let (busy, frames, checkpointed) = checkpoint(connection, WAL_CHECKPOINT_SQL)
        .map_err(Error::sqlite("closing wal checkpoint"))?;
    if busy == 0 {
        return Ok(());
    }
    if readers_in_use > 0 {
        return Err(Error::CheckpointIncomplete {
            readers: readers_in_use,
        });
    }
    tracing::warn!(
        frames,
        checkpointed,
        "sqlitedb: wal kept at close because another connection holds it"
    );
    Ok(())
}
