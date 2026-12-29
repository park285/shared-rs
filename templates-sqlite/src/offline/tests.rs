use std::fs::{self, File, Permissions};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sqlitedb::rusqlite::Connection;
use tempfile::TempDir;
use templates::{Bundle, Contract, Entry, Key, Scope, Spec};

use super::OfflineStore;
use crate::{Error, Operation, SqliteStore};

fn bundle(id: &str) -> Bundle {
    Bundle {
        id: id.into(),
        contract_id: "offline/1".into(),
        defaults_ref: format!("git/{id}"),
        entries: vec![Entry {
            key: Key::new("status", "ko", "plain"),
            scope: Scope::Base,
            body: format!("{id} {{entry}}"),
        }],
    }
}

fn operation(id: &str, expected_generation: i64) -> Operation {
    Operation {
        id: id.into(),
        expected_generation,
        actor: "admin".into(),
        reason: "edit".into(),
    }
}

async fn create(dir: &TempDir) -> (PathBuf, SqliteStore) {
    let path = dir.path().join("한글 100%?#").join("templates.db");
    let contract = Contract::new(
        "offline/1",
        [Spec::simple(Key::new("status", "ko", "plain"), &["entry"])],
    )
    .unwrap();
    let store = SqliteStore::create(&path, contract, bundle("first"), operation("seed", 0))
        .await
        .unwrap();
    store
        .publish(operation("edit", 1), bundle("next"))
        .await
        .unwrap();
    (path, store)
}

async fn closed(dir: &TempDir) -> PathBuf {
    let (path, store) = create(dir).await;
    store.close().await.unwrap();
    path
}

fn alter(path: &Path, sql: &str) {
    let connection = Connection::open(path).unwrap();
    connection.execute_batch(sql).unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
}

#[tokio::test]
async fn closed_store_reads_active_and_older_publications_without_writing() {
    let dir = TempDir::new().unwrap();
    let path = closed(&dir).await;
    let before = fs::read(&path).unwrap();
    let store = OfflineStore::open(&path).unwrap();
    assert_eq!(store.load(None).unwrap(), (2, bundle("next")));
    assert_eq!(store.load(Some(1)).unwrap(), (1, bundle("first")));
    assert!(matches!(store.load(Some(9)), Err(Error::NotFound)));
    drop(store);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
}

#[tokio::test]
async fn running_store_reports_lock_contention() {
    let dir = TempDir::new().unwrap();
    let (path, store) = create(&dir).await;
    assert!(matches!(
        OfflineStore::open(&path),
        Err(Error::File(error)) if error.kind() == ErrorKind::WouldBlock
    ));
    store.close().await.unwrap();
}

#[tokio::test]
async fn unsafe_files_and_pending_recovery_are_rejected() {
    let dir = TempDir::new().unwrap();
    let path = closed(&dir).await;
    let parent = path.parent().unwrap();
    fs::set_permissions(parent, Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        OfflineStore::open(&path),
        Err(Error::SnapshotFile)
    ));
    fs::set_permissions(parent, Permissions::from_mode(0o700)).unwrap();
    let link = parent.join("hard-link");
    fs::hard_link(&path, &link).unwrap();
    assert!(matches!(
        OfflineStore::open(&path),
        Err(Error::SnapshotFile)
    ));
    fs::remove_file(link).unwrap();
    for suffix in ["-wal", "-shm", "-journal"] {
        let companion = parent.join(format!("templates.db{suffix}"));
        File::create(&companion).unwrap();
        assert!(matches!(
            OfflineStore::open(&path),
            Err(Error::File(error)) if error.to_string().contains("template recovery required")
        ));
        fs::remove_file(companion).unwrap();
    }
    assert!(OfflineStore::open(&path).is_ok());
}

#[tokio::test]
async fn missing_altered_and_unknown_migrations_are_rejected() {
    for (sql, pending) in [
        ("DELETE FROM sqlitedb_migrations WHERE version = 2", true),
        (
            "UPDATE sqlitedb_migrations SET sha256 = zeroblob(32) WHERE version = 1",
            false,
        ),
        (
            "INSERT INTO sqlitedb_migrations VALUES (3, '0003_new.sql', zeroblob(32), 1)",
            false,
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let path = closed(&dir).await;
        alter(&path, sql);
        let error = OfflineStore::open(&path).unwrap().load(None).unwrap_err();
        assert_eq!(matches!(error, Error::NotFound), pending, "{sql}: {error}");
        assert_eq!(
            matches!(error, Error::Database(_)),
            !pending,
            "{sql}: {error}"
        );
    }
}
