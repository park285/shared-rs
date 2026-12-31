use std::assert_matches;
use std::fs::{self, DirBuilder, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::time::Duration;

use rusqlite::{Connection, StatementStatus};
use tempfile::TempDir;

use super::{db_path, exec, open, options, query};
use crate::{Attached, Db, Error, Options, Owner, WriteOptions};

type Mutation = fn(&mut Options);

const WRITER_PRAGMAS: [&str; 6] = [
    "synchronous",
    "foreign_keys",
    "journal_size_limit",
    "busy_timeout",
    "query_only",
    "temp_store",
];

fn settings(connection: &Connection, names: &[&str]) -> rusqlite::Result<Vec<i64>> {
    names
        .iter()
        .map(|name| connection.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0)))
        .collect()
}

fn rejects_double_quoted_strings(connection: &Connection) -> bool {
    connection
        .query_row(r#"SELECT "text""#, [], |row| row.get::<_, String>(0))
        .is_err()
}

#[tokio::test]
async fn open_applies_durable_settings() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    let db = open(&path, &options()).await;
    let writer = db
        .write(WriteOptions::default(), |transaction| {
            let mode: String =
                transaction.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
            Ok::<_, rusqlite::Error>((
                mode,
                settings(transaction, &WRITER_PRAGMAS)?,
                rejects_double_quoted_strings(transaction),
            ))
        })
        .await
        .expect("writer settings");
    let reader = db
        .read(|connection| {
            Ok::<_, Error>((
                settings(connection, &["query_only", "foreign_keys", "temp_store"])?,
                rejects_double_quoted_strings(connection),
            ))
        })
        .await
        .expect("reader settings");
    assert_eq!(
        writer,
        ("wal".to_owned(), vec![2, 1, 8 << 20, 2000, 0, 2], true)
    );
    assert_eq!(reader, (vec![1, 1, 2], true));
    assert_ne!(format!("{db:?}"), "");
    db.close().await.expect("close");
}

fn runs_kept_by_cached_statements(connection: &Connection) -> rusqlite::Result<Vec<i32>> {
    let statements: Vec<String> = (0..256).map(|value| format!("SELECT {value}")).collect();
    for sql in &statements {
        connection
            .prepare_cached(sql)?
            .query_row([], |row| row.get::<_, i64>(0))?;
    }
    statements
        .iter()
        .map(|sql| {
            let statement = connection.prepare_cached(sql)?;
            Ok(statement.get_status(StatementStatus::Run))
        })
        .collect()
}

#[tokio::test]
async fn writer_and_readers_reuse_more_than_sixteen_cached_statements() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    let writer = db
        .write(WriteOptions::default(), |transaction| {
            runs_kept_by_cached_statements(transaction)
        })
        .await
        .expect("writer statements");
    let reader = db
        .read(|connection| Ok::<_, Error>(runs_kept_by_cached_statements(connection)?))
        .await
        .expect("reader statements");
    assert_eq!((writer, reader), (vec![1; 256], vec![1; 256]));
    db.close().await.expect("close");
}

#[tokio::test]
async fn reader_rejects_writes() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    exec(&db, "CREATE TABLE t (v INTEGER) STRICT").await;
    let inserted = db
        .read(|connection| Ok::<_, Error>(connection.execute("INSERT INTO t VALUES (1)", [])?))
        .await;
    assert!(inserted.is_err());
    db.close().await.expect("close");
}

#[tokio::test]
async fn open_admits_one_owner() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    let opts = options();
    let first = open(&path, &opts).await;
    let second = Db::<Owner>::open(path.clone(), opts.clone()).await;
    let first_closed = first.close().await;
    let reopened = Db::<Owner>::open(path, opts)
        .await
        .expect("reopen after close");
    assert!(matches!(second, Err(Error::InUse)) && first_closed.is_ok());
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn dropping_an_open_database_releases_it() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    let opts = options();
    drop(open(&path, &opts).await);
    open(&path, &opts)
        .await
        .close()
        .await
        .expect("reopen after drop");
}

#[tokio::test]
async fn attach_shares_the_owners_database() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    let opts = options();
    let owner = open(&path, &opts).await;
    exec(&owner, "CREATE TABLE t (v INTEGER) STRICT").await;
    let guest = Db::<Attached>::attach(path, opts).await.expect("attach");
    assert_ne!(format!("{guest:?}"), "");
    guest
        .write(WriteOptions::default(), |transaction| {
            transaction.execute("INSERT INTO t VALUES (7)", [])
        })
        .await
        .expect("insert through guest");
    guest.checkpoint().await.expect("guest checkpoint");
    guest.close().await.expect("close guest");
    assert_eq!(
        query::<_, i64>(&owner, "SELECT v FROM t".to_owned()).await,
        7
    );
    owner.checkpoint().await.expect("owner checkpoint");
    owner.close().await.expect("close owner");
}

#[tokio::test]
async fn attach_requires_an_existing_database() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    DirBuilder::new()
        .mode(0o700)
        .create(path.directory())
        .expect("database directory");
    let attached = Db::<Attached>::attach(path.clone(), options()).await;
    assert!(matches!(attached, Err(Error::Io { .. })) && !path.as_path().exists());
}

#[tokio::test]
async fn open_rejects_a_shared_directory() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    fs::create_dir(path.directory()).expect("database directory");
    fs::set_permissions(path.directory(), Permissions::from_mode(0o750)).expect("mode");
    let opened = Db::<Owner>::open(path, options()).await;
    assert_matches!(opened, Err(Error::SharedDirectory { mode: 0o750, .. }));
}

#[tokio::test]
async fn open_and_attach_reject_invalid_options() {
    let dir = TempDir::new().expect("dir");
    let path = db_path(&dir);
    let base = options();
    let mutations: [Mutation; 5] = [
        |options| options.read_connections = 0,
        |options| options.connection_max_idle = Duration::ZERO,
        |options| options.busy_timeout = Duration::ZERO,
        |options| options.journal_size_limit = 0,
        |options| options.checkpoint_interval = Duration::ZERO,
    ];
    let mut open_rejected = 0;
    let mut attach_rejected = 0;
    for mutate in mutations {
        let mut opts = base.clone();
        mutate(&mut opts);
        open_rejected += usize::from(matches!(
            Db::<Owner>::open(path.clone(), opts.clone()).await,
            Err(Error::Options(_))
        ));
        attach_rejected += usize::from(matches!(
            Db::<Attached>::attach(path.clone(), opts).await,
            Err(Error::Options(_))
        ));
    }
    assert_eq!(
        (open_rejected, attach_rejected, path.as_path().exists()),
        (5, 5, false)
    );
}
