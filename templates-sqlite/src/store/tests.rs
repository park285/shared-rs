mod distribution;

use std::assert_matches;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sqlitedb::rusqlite::Connection;
use tempfile::TempDir;
use templates::{Bundle, Contract, Entry, Key, Scope, Spec};

use crate::{Action, Error, Operation, Snapshot, SqliteStore};

fn key() -> Key {
    Key::new("status.latest", "ko", "plain")
}

fn contract() -> Contract {
    Contract::new("game/1", [Spec::simple(key(), &["entry"])]).unwrap()
}

fn bundle(id: &str) -> Bundle {
    let entries = [Scope::Base, Scope::Global, Scope::Room("a".into())]
        .into_iter()
        .zip(["base", "global", "room"])
        .map(|(scope, name)| Entry {
            key: key(),
            scope,
            body: format!("{id} {name} {{entry}}"),
        })
        .collect();
    Bundle {
        id: id.into(),
        contract_id: "game/1".into(),
        defaults_ref: format!("git/{id}"),
        entries,
    }
}

fn op(id: &str, expected_generation: i64) -> Operation {
    Operation {
        id: id.into(),
        expected_generation,
        actor: "admin".into(),
        reason: "edit".into(),
    }
}

fn path(dir: &TempDir) -> PathBuf {
    dir.path().join("private").join("templates.db")
}

async fn create(path: &Path) -> SqliteStore {
    SqliteStore::create(path, contract(), bundle("first"), op("seed", 0))
        .await
        .unwrap()
}

fn render(snapshot: &Snapshot) -> String {
    snapshot
        .for_room("a", "ko", "plain")
        .render_key("status.latest", &json!({"entry":"{x}"}))
        .unwrap()
}

#[tokio::test]
async fn preview_publish_and_restore_keep_whole_snapshots() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    let first = store.snapshot();
    let mut next = bundle("next");
    next.entries.pop();
    let preview = store.preview(next.clone()).unwrap();
    assert_eq!(preview.bundle(), &next);
    assert_eq!(store.history(None, 5).await.unwrap().len(), 1);
    let record = store.publish(op("edit", 1), next.clone()).await.unwrap();
    assert_eq!(record.generation, 2);
    assert_eq!(record.action, Action::Publish);
    assert_eq!(render(&first), "first room {x}");
    let second = store.snapshot();
    assert_eq!(render(&second), "next global {x}");
    store.close().await.unwrap();
    assert_eq!(render(&second), "next global {x}");
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(store.snapshot().bundle(), &next);
    assert_eq!(store.operation("edit").await.unwrap(), Some(record));
    let undo = store.rollback(op("undo", 2), 1).await.unwrap();
    assert_eq!((undo.generation, undo.action), (3, Action::Rollback));
    assert_eq!(store.snapshot().bundle(), first.bundle());
    assert_eq!(store.bundle_at(2).await.unwrap(), next);
    assert_eq!(render(&second), "next global {x}");
    let history = store.history(Some(3), 1).await.unwrap();
    assert_eq!(history[0].generation, 2);
    assert_eq!(history.len(), 1);
    store.close().await.unwrap();
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(store.snapshot().generation, 3);
    assert_eq!(store.snapshot().bundle(), first.bundle());
    assert_eq!(store.rollback(op("undo", 2), 1).await.unwrap(), undo);
    assert_matches!(
        store.publish(op("stale", 1), bundle("late")).await,
        Err(Error::Conflict { actual: 3, .. }),
    );
}

#[tokio::test]
async fn closing_right_after_opening_does_not_wait_for_the_next_poll() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    create(&path).await.close().await.unwrap();
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), store.close())
        .await
        .expect("close waited for the publication monitor")
        .unwrap();
}

#[tokio::test]
async fn same_operation_is_idempotent_across_reordering_and_later_edits() {
    let dir = TempDir::new().unwrap();
    let store = create(&path(&dir)).await;
    let mut next = bundle("next");
    let record = store.publish(op("edit", 1), next.clone()).await.unwrap();
    store.rollback(op("undo", 2), 1).await.unwrap();
    next.entries.reverse();
    let again = store.publish(op("edit", 1), next.clone()).await.unwrap();
    assert_eq!(record, again);
    assert_eq!(store.snapshot().generation, 3);
    assert_eq!(render(&store.snapshot()), "first room {x}");
    let mut different = op("edit", 1);
    different.actor = "other".into();
    assert_matches!(
        store.publish(different, next.clone()).await,
        Err(Error::OperationConflict)
    );
    next.entries[0].body.push('!');
    assert_matches!(
        store.publish(op("edit", 1), next).await,
        Err(Error::OperationConflict)
    );
    assert_eq!(store.history(None, 10).await.unwrap().len(), 3);
}

#[tokio::test]
async fn concurrent_editors_cannot_publish_from_the_same_generation() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    let (left, right) = tokio::join!(
        store.publish(op("a", 1), bundle("a")),
        store.publish(op("b", 1), bundle("b"))
    );
    let (winner, loser) = if left.is_ok() {
        (left, right)
    } else {
        (right, left)
    };
    assert_matches!(
        loser,
        Err(Error::Conflict {
            expected: 1,
            actual: 2
        }),
    );
    assert_eq!(store.snapshot().bundle().id, winner.unwrap().bundle_id);
    assert_eq!(store.status().await.unwrap().stored_generation, 2);
    let count: i64 = Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM template_bundle", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn invalid_edits_and_late_sql_errors_leave_no_partial_bundle() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    let active = store.snapshot();
    let mut broken = bundle("next");
    broken.entries[2].body = "{enrty}".into();
    assert!(store.preview(broken.clone()).is_err());
    assert_matches!(
        store.publish(op("edit", 1), broken).await,
        Err(Error::Template(_))
    );
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER stop BEFORE INSERT ON template_publication
        BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    )
    .unwrap();
    assert_matches!(
        store.publish(op("edit", 1), bundle("next")).await,
        Err(Error::Sql(_))
    );
    assert!(Arc::ptr_eq(&store.snapshot(), &active));
    assert_eq!(store.operation("edit").await.unwrap(), None);
    conn.execute_batch("DROP TRIGGER stop").unwrap();
    let record = store.publish(op("edit", 1), bundle("next")).await.unwrap();
    assert_eq!(record.generation, 2);
}

#[tokio::test]
async fn initialization_is_explicit_and_reopen_revalidates_the_contract() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    assert_matches!(
        SqliteStore::open(&path, contract()).await,
        Err(Error::NotFound)
    );
    assert!(!path.exists());
    let mut invalid = bundle("init");
    invalid.entries.clear();
    assert!(
        SqliteStore::create(&path, contract(), invalid, op("init", 0))
            .await
            .is_err()
    );
    assert!(!path.exists());
    let store = create(&path).await;
    assert!(SqliteStore::open(&path, contract()).await.is_err());
    store.close().await.unwrap();
    assert!(
        SqliteStore::create(&path, contract(), bundle("replacement"), op("x", 0))
            .await
            .is_err()
    );
    let other = Contract::new("game/1", [Spec::simple(key(), &["question"])]).unwrap();
    assert_matches!(
        SqliteStore::open(&path, other).await,
        Err(Error::Template(_))
    );
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(render(&store.snapshot()), "first room {x}");
}

#[tokio::test]
async fn sql_guards_protect_published_and_historical_rows() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    store.publish(op("edit", 1), bundle("next")).await.unwrap();
    let conn = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE template_text SET body = 'bad' WHERE bundle_id = 'first'",
        "DELETE FROM template_publication",
        "INSERT OR REPLACE INTO template_bundle VALUES ('first', 'other', 'changed')",
        "INSERT INTO template_text VALUES ('first', 'x', 'ko', 'plain', 'base', '', 'changed')",
        "INSERT INTO template_publication VALUES (4,'first','rollback','x','fp','a','r',0)",
        "INSERT INTO template_publication VALUES (3,'first','publish','x','fp','a','r',0)",
    ] {
        assert!(conn.execute_batch(sql).is_err(), "{sql}");
    }
    assert_eq!(store.bundle_at(1).await.unwrap(), bundle("first"));
}

#[tokio::test]
async fn reconciliation_validates_before_swapping_and_preserves_last_good_snapshot() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    store.publish(op("edit", 1), bundle("next")).await.unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO template_publication VALUES (3,'first','rollback','r','fp','a','r',0)",
    )
    .unwrap();
    assert_eq!(store.snapshot().generation, 2);
    store.reconcile().await.unwrap();
    assert_eq!(store.snapshot().generation, 3);
    conn.execute_batch(
        "INSERT INTO template_bundle VALUES ('bad','game/1','ref');
        INSERT INTO template_text VALUES ('bad','status.latest','ko','plain','base','','{typo}');
        INSERT INTO template_publication VALUES (4,'bad','publish','b','fp','a','r',0);",
    )
    .unwrap();
    assert_matches!(store.reconcile().await, Err(Error::Template(_)));
    assert_eq!(render(&store.snapshot()), "first room {x}");
    let status = store.status().await.unwrap();
    assert_eq!(status.stored_generation, 4);
    assert_eq!(status.applied_generation, 3);
    assert_eq!(status.reconcile_failures, 1);
}

#[tokio::test]
async fn cancelling_the_waiter_does_not_cancel_commit_and_activation() {
    let dir = TempDir::new().unwrap();
    let store = create(&path(&dir)).await;
    let guard = store.inner.writer.lock().await;
    let request = super::prepare(
        Arc::clone(&store.inner.contract),
        bundle("next"),
        op("edit", 1),
        None,
    )
    .await
    .unwrap();
    drop(store.enqueue(request));
    tokio::task::yield_now().await;
    assert_eq!(store.snapshot().generation, 1);
    drop(guard);
    tokio::time::timeout(Duration::from_secs(3), async {
        while store.snapshot().generation < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        store.operation("edit").await.unwrap().unwrap().generation,
        2
    );
    assert_eq!(render(&store.snapshot()), "next room {x}");
}

#[tokio::test]
async fn uncertain_outcomes_require_a_matching_durable_operation() {
    use sqlitedb::rusqlite::Error::InvalidQuery;

    let dir = TempDir::new().unwrap();
    let store = create(&path(&dir)).await;
    let request = super::prepare(
        Arc::clone(&store.inner.contract),
        bundle("next"),
        op("edit", 1),
        None,
    )
    .await
    .unwrap();
    let db = &store.inner.db;
    assert_matches!(
        request.recover(db, InvalidQuery).await,
        Err(Error::CommitUnknown { .. })
    );
    assert_eq!(store.history(None, 10).await.unwrap().len(), 1);
    let record = store.publish(op("edit", 1), bundle("next")).await.unwrap();
    assert_eq!(request.recover(db, InvalidQuery).await.unwrap(), record);
    let other = super::prepare(
        Arc::clone(&store.inner.contract),
        bundle("other"),
        op("edit", 1),
        None,
    )
    .await
    .unwrap();
    assert_matches!(
        other.recover(db, InvalidQuery).await,
        Err(Error::OperationConflict)
    );
    assert_eq!(store.history(None, 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn unknown_initial_commit_can_be_reconciled_after_reopening() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let store = create(&path).await;
    let request = super::prepare(
        Arc::clone(&store.inner.contract),
        bundle("first"),
        op("seed", 0),
        None,
    )
    .await
    .unwrap();
    store.close().await.unwrap();
    let error = request
        .recover(&store.inner.db, sqlitedb::rusqlite::Error::InvalidQuery)
        .await
        .unwrap_err();
    let error =
        super::failed_creation(sqlitedb::DbPath::try_from(path.as_path()).unwrap(), error).await;
    assert_matches!(error, Error::CommitUnknown { operation_id, .. } if operation_id == "seed");
    let reopened = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(
        reopened
            .operation("seed")
            .await
            .unwrap()
            .unwrap()
            .generation,
        1
    );
    assert_eq!(render(&reopened.snapshot()), "first room {x}");
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn aborted_initial_publication_releases_its_reservation() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let reserved = super::reserve(sqlitedb::DbPath::try_from(path.as_path()).unwrap()).unwrap();
    let error = super::failed_creation(reserved, Error::Expired).await;
    assert_matches!(error, Error::Expired);
    let replacement = create(&path).await;
    assert_eq!(replacement.snapshot().generation, 1);
    replacement.close().await.unwrap();
}

#[test]
fn a_reserved_file_that_stays_is_reported_and_the_rest_are_removed() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("templates.db");
    let wal = dir.path().join("templates.db-wal");
    let lock = dir.path().join("templates.db.lock");
    for file in [&db_path, &lock] {
        std::fs::write(file, b"reserved").unwrap();
    }
    std::fs::create_dir(&wal).unwrap();

    assert_matches!(super::cleanup_reserved(&db_path), Err(Error::File(_)));
    assert!(wal.exists() && !db_path.exists() && !lock.exists());

    std::fs::remove_dir(&wal).unwrap();
    super::cleanup_reserved(&db_path).unwrap();
}

#[tokio::test]
async fn failed_open_closes_database_without_leaving_wal_companions() {
    let dir = TempDir::new().unwrap();
    let db_path = path(&dir);
    let store = create(&db_path).await;
    store.close().await.unwrap();

    let wal = PathBuf::from(format!("{}-wal", db_path.display()));
    let shm = PathBuf::from(format!("{}-shm", db_path.display()));
    assert!(!wal.exists());
    assert!(!shm.exists());

    let other = Contract::new("game/1", [Spec::simple(key(), &["question"])]).unwrap();
    assert_matches!(
        SqliteStore::open(&db_path, other).await,
        Err(Error::Template(_))
    );
    assert!(!wal.exists());
    assert!(!shm.exists());
}
