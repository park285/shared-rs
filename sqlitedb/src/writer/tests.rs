use std::time::Duration;

use rusqlite::{Connection, ffi};
use tempfile::TempDir;
use tokio::time::Instant;

use super::{Bound, Budget};
use crate::{Error, Options, connect};

const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

fn busy_timeout(connection: &Connection) -> i64 {
    connection
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .expect("busy timeout")
}

#[test]
fn begin_failures_become_deadlines_only_when_the_wait_ran_out() {
    let bound = Bound::default();
    let failure = |code| rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
    let expired = Budget::new(&bound, Some(Instant::now()), BUSY_TIMEOUT);
    let pending = Budget::new(
        &bound,
        Some(Instant::now() + Duration::from_secs(60)),
        BUSY_TIMEOUT,
    );
    let errors = [
        expired.begin_error(failure(ffi::SQLITE_BUSY)),
        expired.begin_error(failure(ffi::SQLITE_INTERRUPT)),
        expired.begin_error(failure(ffi::SQLITE_CORRUPT)),
        expired.begin_error(failure(ffi::SQLITE_IOERR)),
        pending.begin_error(failure(ffi::SQLITE_BUSY)),
    ];
    assert!(
        matches!(
            errors,
            [
                Error::Deadline,
                Error::Deadline,
                Error::Sqlite {
                    action: "begin",
                    ..
                },
                Error::Sqlite {
                    action: "begin",
                    ..
                },
                Error::Sqlite {
                    action: "begin",
                    ..
                },
            ]
        ),
        "{errors:?}"
    );
}

#[test]
fn commits_wait_for_locks_with_the_configured_busy_timeout() {
    let dir = TempDir::new().expect("dir");
    let options = Options {
        path: dir.path().join("state.db"),
        read_connections: 1,
        connection_max_idle: Duration::from_secs(60),
        busy_timeout: BUSY_TIMEOUT,
        journal_size_limit: 8 << 20,
        checkpoint_interval: Duration::from_secs(3600),
    };
    let connection = connect::writer(&options, true).expect("writer");
    let bound = Bound::default();
    let budget = Budget::new(
        &bound,
        Some(Instant::now() + Duration::from_millis(5)),
        BUSY_TIMEOUT,
    );
    budget.arm(&connection).expect("arm");
    let armed = busy_timeout(&connection);
    budget.settle(&connection).expect("settle");
    assert_eq!((armed <= 6, busy_timeout(&connection)), (true, 2000));
}
