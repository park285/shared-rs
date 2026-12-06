use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::{DbPath, Error, Options};

const WRITER_SETTINGS_SQL: &str = include_str!("../queries/writer_settings.sql");

pub fn writer(path: &DbPath, options: &Options, create: bool) -> Result<Connection, Error> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let pragmas = format!(
        "PRAGMA busy_timeout = {};\nPRAGMA journal_mode = wal;\nPRAGMA synchronous = full;\nPRAGMA foreign_keys = 1;\nPRAGMA journal_size_limit = {};",
        options.busy_timeout.as_millis(),
        options.journal_size_limit
    );
    let connection = open(path, flags, &pragmas)?;
    verify_writer(&connection, options)?;
    Ok(connection)
}

pub fn reader(path: &DbPath, options: &Options) -> Result<Connection, Error> {
    let pragmas = format!(
        "PRAGMA busy_timeout = {};\nPRAGMA foreign_keys = 1;\nPRAGMA query_only = 1;",
        options.busy_timeout.as_millis()
    );
    open(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        &pragmas,
    )
}

fn open(path: &DbPath, flags: OpenFlags, pragmas: &str) -> Result<Connection, Error> {
    let connection = Connection::open_with_flags(path.as_path(), flags)
        .map_err(Error::sqlite("open connection"))?;
    for config in [
        DbConfig::SQLITE_DBCONFIG_DQS_DML,
        DbConfig::SQLITE_DBCONFIG_DQS_DDL,
    ] {
        connection
            .set_db_config(config, false)
            .map_err(Error::sqlite("disable double-quoted string literals"))?;
    }
    connection
        .execute_batch(pragmas)
        .map_err(Error::sqlite("apply connection settings"))?;
    Ok(connection)
}

fn verify_writer(connection: &Connection, options: &Options) -> Result<(), Error> {
    let (mode, synchronous, foreign_keys, limit, busy): (String, i64, i64, i64, u128) = connection
        .query_row(WRITER_SETTINGS_SQL, [], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, u32>(4)?.into(),
            ))
        })
        .map_err(Error::sqlite("read writer settings"))?;
    if mode == "wal"
        && synchronous == 2
        && foreign_keys == 1
        && limit == options.journal_size_limit
        && busy == options.busy_timeout.as_millis()
    {
        return Ok(());
    }
    Err(Error::Settings(format!(
        "journal_mode={mode} synchronous={synchronous} foreign_keys={foreign_keys} journal_size_limit={limit} busy_timeout={busy}"
    )))
}
