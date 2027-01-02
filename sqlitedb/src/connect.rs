use std::fmt::Write as _;
use std::path::Path;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::{error::Error, options::Options, path::DbPath};

const WRITER_SETTINGS_SQL: &str = include_str!("../queries/writer_settings.sql");
const IMMUTABLE_READER_PRAGMAS_SQL: &str = include_str!("../queries/immutable_reader_pragmas.sql");
const STATEMENT_CACHE_CAPACITY: usize = 256;

pub fn writer(path: &DbPath, options: &Options, create: bool) -> Result<Connection, Error> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let pragmas = format!(
        "PRAGMA busy_timeout = {};\nPRAGMA journal_mode = wal;\nPRAGMA synchronous = full;\nPRAGMA foreign_keys = 1;\nPRAGMA journal_size_limit = {};\nPRAGMA temp_store = memory;",
        options.busy_timeout.as_millis(),
        options.journal_size_limit
    );
    let connection = open(path, flags, &pragmas)?;
    verify_writer(&connection, options)?;
    Ok(connection)
}

pub fn reader(path: &DbPath, options: &Options) -> Result<Connection, Error> {
    let pragmas = format!(
        "PRAGMA busy_timeout = {};\nPRAGMA foreign_keys = 1;\nPRAGMA query_only = 1;\nPRAGMA temp_store = memory;",
        options.busy_timeout.as_millis()
    );
    open(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        &pragmas,
    )
}

pub fn open_immutable(path: &Path) -> Result<Connection, Error> {
    open(
        immutable_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
        IMMUTABLE_READER_PRAGMAS_SQL,
    )
}

fn immutable_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte == b'/' {
            uri.push('/');
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    uri
}

fn open(path: impl AsRef<Path>, flags: OpenFlags, pragmas: &str) -> Result<Connection, Error> {
    let connection =
        Connection::open_with_flags(path, flags).map_err(Error::sqlite("open connection"))?;
    connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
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

struct WriterSettings {
    mode: String,
    synchronous: i64,
    foreign_keys: i64,
    limit: i64,
    busy: u128,
    temp_store: i64,
}

fn verify_writer(connection: &Connection, options: &Options) -> Result<(), Error> {
    let settings = connection
        .query_row(WRITER_SETTINGS_SQL, [], |row| {
            Ok(WriterSettings {
                mode: row.get(0)?,
                synchronous: row.get(1)?,
                foreign_keys: row.get(2)?,
                limit: row.get(3)?,
                busy: row.get::<_, u32>(4)?.into(),
                temp_store: row.get(5)?,
            })
        })
        .map_err(Error::sqlite("read writer settings"))?;
    if settings.mode == "wal"
        && settings.synchronous == 2
        && settings.foreign_keys == 1
        && settings.limit == options.journal_size_limit
        && settings.busy == options.busy_timeout.as_millis()
        && settings.temp_store == 2
    {
        return Ok(());
    }
    Err(Error::Settings(format!(
        "journal_mode={} synchronous={} foreign_keys={} journal_size_limit={} busy_timeout={} temp_store={}",
        settings.mode,
        settings.synchronous,
        settings.foreign_keys,
        settings.limit,
        settings.busy,
        settings.temp_store
    )))
}
