use std::fs::{self, DirBuilder, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::time::Duration;

use rusqlite::Connection;
use tempfile::TempDir;

use super::{exec, open, options, query};
use crate::{Db, Error, Options, WriteOptions};

type Mutation = fn(&mut Options);

const WRITER_PRAGMAS: [&str; 5] = [
    "synchronous",
    "foreign_keys",
    "journal_size_limit",
    "busy_timeout",
    "query_only",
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
    let db = open(&options(&dir)).await;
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
                settings(connection, &["query_only", "foreign_keys"])?,
                rejects_double_quoted_strings(connection),
            ))
        })
        .await
        .expect("reader settings");
    assert_eq!(
        writer,
        ("wal".to_owned(), vec![2, 1, 8 << 20, 2000, 0], true)
    );
    assert_eq!(reader, (vec![1, 1], true));
    db.close().await.expect("close");
}

#[tokio::test]
async fn reader_rejects_writes() {
    let dir = TempDir::new().expect("dir");
    let db = open(&options(&dir)).await;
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
    let options = options(&dir);
    let first = open(&options).await;
    let second = Db::open(options.clone()).await;
    let first_closed = first.close().await;
    let reopened = Db::open(options.clone()).await.expect("reopen after close");
    assert!(matches!(second, Err(Error::InUse)) && first_closed.is_ok());
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn dropping_an_open_database_releases_it() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    drop(open(&options).await);
    open(&options)
        .await
        .close()
        .await
        .expect("reopen after drop");
}

#[tokio::test]
async fn attach_shares_the_owners_database() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    let owner = open(&options).await;
    exec(&owner, "CREATE TABLE t (v INTEGER) STRICT").await;
    let guest = Db::attach(options.clone()).await.expect("attach");
    guest
        .write(WriteOptions::default(), |transaction| {
            transaction.execute("INSERT INTO t VALUES (7)", [])
        })
        .await
        .expect("insert through guest");
    guest.close().await.expect("close guest");
    assert_eq!(query::<i64>(&owner, "SELECT v FROM t".to_owned()).await, 7);
    owner.close().await.expect("close owner");
}

#[tokio::test]
async fn attach_requires_an_existing_database() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    DirBuilder::new()
        .mode(0o700)
        .create(options.directory())
        .expect("database directory");
    let attached = Db::attach(options.clone()).await;
    assert!(matches!(attached, Err(Error::Io { .. })) && !options.path.exists());
}

#[tokio::test]
async fn open_rejects_a_shared_directory() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    fs::create_dir(options.directory()).expect("database directory");
    fs::set_permissions(options.directory(), Permissions::from_mode(0o750)).expect("mode");
    let opened = Db::open(options).await;
    assert!(matches!(
        opened,
        Err(Error::SharedDirectory { mode: 0o750, .. })
    ));
}

#[tokio::test]
async fn open_rejects_invalid_options() {
    let dir = TempDir::new().expect("dir");
    let base = options(&dir);
    let mutations: [Mutation; 6] = [
        |options| options.path = "state.db".into(),
        |options| options.read_connections = 0,
        |options| options.connection_max_idle = Duration::ZERO,
        |options| options.busy_timeout = Duration::ZERO,
        |options| options.journal_size_limit = 0,
        |options| options.checkpoint_interval = Duration::ZERO,
    ];
    let mut rejected = 0;
    for mutate in mutations {
        let mut options = base.clone();
        mutate(&mut options);
        rejected += usize::from(matches!(Db::open(options).await, Err(Error::Options(_))));
    }
    assert_eq!((rejected, base.path.exists()), (6, false));
}
