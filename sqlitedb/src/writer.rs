use std::mem;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};
use tokio::time::Instant;

use crate::gate::Priority;
use crate::{DbPath, Error, Options, connect};

const NO_BUSY_WAIT_SQL: &str = include_str!("../queries/no_busy_wait.sql");
const WAL_CHECKPOINT_SQL: &str = include_str!("../queries/wal_checkpoint.sql");
const WAL_CHECKPOINT_PASSIVE_SQL: &str = include_str!("../queries/wal_checkpoint_passive.sql");
const PROGRESS_STEPS: i32 = 1000;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteOptions {
    pub priority: Priority,
    pub deadline: Option<Instant>,
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError<E> {
    #[error("sqlitedb: write not started")]
    NotStarted(#[source] Error),
    #[error("sqlitedb: write rolled back")]
    Aborted(#[source] E),
    #[error("sqlitedb: write rolled back: deadline passed before commit")]
    Expired,
    #[error("sqlitedb: write rolled back")]
    RolledBack(#[source] Error),
    #[error("sqlitedb: commit failed, outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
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
    path: DbPath,
    options: Options,
    bound: Arc<Bound>,
    slot: Mutex<Slot>,
}

impl Writer {
    pub fn new(path: DbPath, options: Options, mut connection: Connection) -> Result<Self, Error> {
        let bound = Arc::default();
        Bound::install(&bound, &mut connection)?;
        Ok(Self {
            path,
            options,
            bound,
            slot: Mutex::new(Slot::idle(connection)),
        })
    }

    pub fn transact<T, E, F>(&self, deadline: Option<Instant>, apply: F) -> Result<T, WriteError<E>>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, E>,
    {
        let budget = Budget::new(&self.bound, deadline, self.options.busy_timeout);
        if budget.expired() {
            return Err(WriteError::NotStarted(Error::Deadline));
        }
        let mut connection = self.take().map_err(WriteError::NotStarted)?;
        let settled = match budget.arm(&connection) {
            Ok(()) => run(&mut connection, &budget, apply),
            Err(error) => Settled::discard(WriteError::NotStarted(error)),
        };
        if settled.reusable {
            match budget.settle(&connection) {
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
            Slot::Empty if owner => connect::writer(&self.path, &self.options, false)?,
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
        let previous = {
            let mut slot = self.lock();
            if matches!(*slot, Slot::Closed) {
                return Err(Error::Closed);
            }
            mem::replace(&mut *slot, Slot::Empty)
        };
        if let Slot::Idle { connection, .. } = previous {
            return Ok(connection);
        }
        let mut connection = connect::writer(&self.path, &self.options, false)?;
        Bound::install(&self.bound, &mut connection)?;
        Ok(connection)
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

#[derive(Debug)]
struct Bound {
    epoch: Instant,
    applying: AtomicBool,
    has_deadline: AtomicBool,
    deadline_nanos: AtomicU64,
    interrupted: AtomicBool,
}

impl Default for Bound {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            applying: AtomicBool::new(false),
            has_deadline: AtomicBool::new(false),
            deadline_nanos: AtomicU64::new(0),
            interrupted: AtomicBool::new(false),
        }
    }
}

impl Bound {
    fn install(this: &Arc<Self>, connection: &mut Connection) -> Result<(), Error> {
        let bound = Arc::clone(this);
        connection
            .commit_hook(Some(move || bound.applying.load(Ordering::Acquire)))
            .map_err(Error::sqlite("refuse commits inside the write"))?;
        let bound = Arc::clone(this);
        connection
            .progress_handler(PROGRESS_STEPS, Some(move || bound.interrupt()))
            .map_err(Error::sqlite("bound statements"))
    }

    fn arm_deadline(&self, deadline: Option<Instant>) {
        if let Some(deadline) = deadline {
            let nanos = u64::try_from(deadline.saturating_duration_since(self.epoch).as_nanos())
                .unwrap_or(u64::MAX);
            self.deadline_nanos.store(nanos, Ordering::Release);
            self.has_deadline.store(true, Ordering::Release);
        } else {
            self.has_deadline.store(false, Ordering::Release);
        }
        self.interrupted.store(false, Ordering::Release);
        self.applying.store(true, Ordering::Release);
    }

    fn clear(&self) {
        self.applying.store(false, Ordering::Release);
        self.has_deadline.store(false, Ordering::Release);
    }

    fn interrupt(&self) -> bool {
        if !self.applying.load(Ordering::Acquire) || !self.has_deadline.load(Ordering::Acquire) {
            return false;
        }
        let elapsed = u64::try_from(
            Instant::now()
                .saturating_duration_since(self.epoch)
                .as_nanos(),
        )
        .unwrap_or(u64::MAX);
        let passed = elapsed >= self.deadline_nanos.load(Ordering::Acquire);
        if passed {
            self.interrupted.store(true, Ordering::Release);
        }
        passed
    }
}

struct Budget<'a> {
    bound: &'a Bound,
    deadline: Option<Instant>,
    busy_timeout: Duration,
    clamped: std::cell::Cell<bool>,
}

impl<'a> Budget<'a> {
    const fn new(bound: &'a Bound, deadline: Option<Instant>, busy_timeout: Duration) -> Self {
        Self {
            bound,
            deadline,
            busy_timeout,
            clamped: std::cell::Cell::new(false),
        }
    }

    fn arm(&self, connection: &Connection) -> Result<(), Error> {
        if let Some(deadline) = self.deadline {
            let remaining =
                deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1);
            if remaining < self.busy_timeout {
                connection
                    .busy_timeout(remaining)
                    .map_err(Error::sqlite("bound the busy wait"))?;
                self.clamped.set(true);
            }
        }
        self.bound.arm_deadline(self.deadline);
        Ok(())
    }

    fn settle(&self, connection: &Connection) -> Result<(), Error> {
        self.bound.clear();
        if !self.clamped.replace(false) {
            return Ok(());
        }
        connection
            .busy_timeout(self.busy_timeout)
            .map_err(Error::sqlite("restore the busy wait"))
    }

    fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn interrupted(&self) -> bool {
        self.bound.interrupted.load(Ordering::Acquire)
    }

    fn begin_error(&self, source: rusqlite::Error) -> Error {
        let waited = matches!(
            source.sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy | ErrorCode::OperationInterrupted)
        );
        if waited && self.expired() {
            Error::Deadline
        } else {
            Error::Sqlite {
                action: "begin",
                source,
            }
        }
    }
}

impl Drop for Budget<'_> {
    fn drop(&mut self) {
        self.bound.clear();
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

fn run<T, E, F>(connection: &mut Connection, budget: &Budget<'_>, apply: F) -> Settled<T, E>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, E>,
{
    let transaction = match connection.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(transaction) => transaction,
        Err(error) => return Settled::keep(Err(WriteError::NotStarted(budget.begin_error(error)))),
    };
    let applied = apply(&transaction);
    let settled = budget.settle(&transaction);
    match (applied, settled) {
        (Err(_), _) if budget.interrupted() => {
            Settled::rolled_back(WriteError::Expired, transaction)
        }
        (Err(error), _) => Settled::rolled_back(WriteError::Aborted(error), transaction),
        (Ok(_), _) if budget.expired() => Settled::rolled_back(WriteError::Expired, transaction),
        (Ok(_), Err(error)) => {
            roll_back(transaction);
            Settled::discard(WriteError::RolledBack(error))
        }
        (Ok(value), Ok(())) => match transaction.commit() {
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
