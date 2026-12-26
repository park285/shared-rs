use std::fs;
use std::time::Duration;

use serde_json::json;
use sqlitedb::{Db, DbPath, Options};
use tempfile::TempDir;
use templates::{Entry, Scope};
use tokio::time::{sleep, timeout};

use super::{bundle, contract, create, key, op, path, render};
use crate::{Error, SnapshotPublisher, SqliteStore, TemplateReader};

const FILE: &str = "templates.snapshot.json";

#[tokio::test]
async fn upgrade_keeps_v1_room_rows_and_can_roll_back_across_the_migration() {
    let dir = TempDir::new().unwrap();
    let path = path(&dir);
    let db = Db::open(
        DbPath::try_from(path.as_path()).unwrap(),
        Options::default(),
    )
    .await
    .unwrap();
    db.migrate(&super::super::MIGRATIONS[..1]).await.unwrap();
    db.write(sqlitedb::WriteOptions::default(), |tx| tx.execute_batch(
        "INSERT INTO template_bundle VALUES ('old','game/1','ref');
         INSERT INTO template_text VALUES ('old','status.latest','ko','plain','base','','base {entry}');
         INSERT INTO template_text VALUES ('old','status.latest','ko','plain','room','a','old {entry}');
         INSERT INTO template_publication VALUES (1,'old','publish','init','fp','a','r',0);"
    )).await.unwrap();
    db.close().await.unwrap();
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(render(&store.snapshot()), "old {x}");
    let mut next = bundle("next");
    next.entries.push(Entry {
        key: key(),
        scope: Scope::Channel("a".into()),
        body: "news {entry}".into(),
    });
    store.publish(op("edit", 1), next.clone()).await.unwrap();
    store.close().await.unwrap();
    let store = SqliteStore::open(&path, contract()).await.unwrap();
    assert_eq!(store.snapshot().bundle(), &next);
    store.rollback(op("r", 2), 1).await.unwrap();
    assert_eq!(render(&store.snapshot()), "old {x}");
}

#[tokio::test]
async fn a_busy_directory_or_failed_export_cannot_undo_the_commit() {
    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let store = create(&path(&dir)).await;
    let publisher = SnapshotPublisher::open(&public).await.unwrap();
    let mut events = publisher.subscribe();
    store.attach_publisher(publisher).await.unwrap();
    assert!(SnapshotPublisher::open(&public).await.is_err());
    assert_eq!(events.try_recv().unwrap(), 1);
    let reader = TemplateReader::open(&public, contract()).await.unwrap();
    let saved = dir.path().join("old");
    fs::rename(&public, &saved).unwrap();
    let record = store.publish(op("edit", 1), bundle("next")).await.unwrap();
    assert_eq!(record.generation, 2);
    let status = store.status().await.unwrap();
    assert_eq!(status.applied_generation, 2);
    assert_eq!(status.exported_generation, Some(1));
    assert_eq!(status.export_failures, 1);
    assert!(events.try_recv().is_err());
    assert!(reader.refresh().await.is_err());
    assert_eq!(reader.snapshot().generation, 1);
    fs::rename(saved, &public).unwrap();
    store.reconcile().await.unwrap();
    assert_eq!(events.try_recv().unwrap(), 2);
    assert_eq!(reader.refresh().await.unwrap(), 2);
    store.close().await.unwrap();
    assert!(SnapshotPublisher::open(&public).await.is_ok());
}

#[tokio::test]
async fn rejected_files_do_not_regress_or_replace_the_last_valid_snapshot() {
    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let store = create(&path(&dir)).await;
    store
        .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
        .await
        .unwrap();
    let file = public.join(FILE);
    let first = fs::read(&file).unwrap();
    store.publish(op("edit", 1), bundle("next")).await.unwrap();
    let reader = TemplateReader::open(&public, contract()).await.unwrap();
    fs::write(&file, &first).unwrap();
    assert!(matches!(
        reader.refresh().await,
        Err(Error::Conflict { .. })
    ));
    fs::write(&file, b"truncated").unwrap();
    assert!(matches!(
        reader.refresh().await,
        Err(Error::InvalidSnapshot)
    ));
    store.reconcile().await.unwrap();
    assert_eq!(reader.refresh().await.unwrap(), 2);
    let mut draft: serde_json::Value = serde_json::from_slice(&first).unwrap();
    draft["generation"] = json!(2);
    fs::write(&file, serde_json::to_vec(&draft).unwrap()).unwrap();
    assert!(matches!(
        reader.refresh().await,
        Err(Error::InvalidSnapshot)
    ));
    draft["generation"] = json!(3);
    draft["bundle"]["entries"][0]["body"] = json!("{secret}");
    fs::write(&file, serde_json::to_vec(&draft).unwrap()).unwrap();
    assert!(matches!(reader.refresh().await, Err(Error::Template(_))));
    assert_eq!(reader.refresh_failures(), 4);
    assert_eq!(render(&reader.snapshot()), "next room {x}");
}

#[test]
fn a_cancelled_refresh_cannot_publish_after_a_newer_refresh() {
    use std::sync::{Arc, mpsc};
    use std::task::{Context, Waker};

    use tokio::runtime::Builder;

    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let file = public.join(FILE);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let (store, reader) = runtime.block_on(async {
        let store = create(&path(&dir)).await;
        let publisher = SnapshotPublisher::open(&public).await.unwrap();
        store.attach_publisher(publisher).await.unwrap();
        let reader = TemplateReader::open(&public, contract()).await.unwrap();
        store
            .publish(op("edit", 1), bundle("second"))
            .await
            .unwrap();
        (store, reader)
    });
    let second = fs::read(&file).unwrap();
    let first = Arc::downgrade(&reader.snapshot());
    let delayed = Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let (release, wait) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    let blocker = delayed.spawn_blocking(move || {
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    {
        let _entered = delayed.enter();
        let mut refresh = std::pin::pin!(reader.refresh());
        assert!(
            refresh
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    assert_eq!(reader.snapshot().generation, 1);
    runtime.block_on(async {
        store
            .publish(op("newer", 2), bundle("third"))
            .await
            .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(3), reader.refresh())
                .await
                .unwrap()
                .unwrap(),
            3
        );
        store.close().await.unwrap();
    });
    assert!(first.upgrade().is_some());
    fs::write(&file, second).unwrap();
    release.send(()).unwrap();
    delayed.block_on(blocker).unwrap();
    let last = delayed
        .block_on(delayed.spawn_blocking(move || reader.snapshot()))
        .unwrap();
    assert!(first.upgrade().is_none());
    assert_eq!(last.generation, 3);
    assert_eq!(render(&last), "third room {x}");
}

#[tokio::test]
async fn readers_poll_without_notifications_and_can_start_with_the_writer_offline() {
    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let store = create(&path(&dir)).await;
    store
        .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
        .await
        .unwrap();
    let reader = TemplateReader::open(&public, contract()).await.unwrap();
    tokio::task::yield_now().await;
    store.publish(op("edit", 1), bundle("next")).await.unwrap();
    store.close().await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(5), async {
        while reader.snapshot().generation < 2 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let restarted = TemplateReader::open(&public, contract()).await.unwrap();
    assert_eq!(render(&restarted.snapshot()), "next room {x}");
}

#[tokio::test]
async fn fresh_publisher_recovers_corrupted_snapshot_and_rejects_downgrade() {
    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let store = create(&path(&dir)).await;
    store
        .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
        .await
        .unwrap();
    store.publish(op("edit", 1), bundle("next")).await.unwrap();
    let file = public.join(FILE);
    let second = fs::read(&file).unwrap();
    store.close().await.unwrap();

    fs::write(&file, b"truncated").unwrap();
    let reopened = SqliteStore::open(&path(&dir), contract()).await.unwrap();
    reopened
        .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
        .await
        .unwrap();
    let reader = TemplateReader::open(&public, contract()).await.unwrap();
    assert_eq!(reader.snapshot().generation, 2);
    assert_eq!(render(&reader.snapshot()), "next room {x}");
    reopened.close().await.unwrap();

    let mut newer: serde_json::Value = serde_json::from_slice(&second).unwrap();
    newer["generation"] = json!(9);
    fs::write(&file, serde_json::to_vec(&newer).unwrap()).unwrap();
    let reopened = SqliteStore::open(&path(&dir), contract()).await.unwrap();
    assert!(matches!(
        reopened
            .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
            .await,
        Err(Error::Conflict {
            expected: 2,
            actual: 9
        })
    ));
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn snapshot_open_and_publish_reject_symlink_file() {
    let dir = TempDir::new().unwrap();
    let public = dir.path().join("public");
    let store = create(&path(&dir)).await;
    store
        .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
        .await
        .unwrap();
    let file = public.join(FILE);
    let saved = fs::read(&file).unwrap();
    store.close().await.unwrap();

    let external = dir.path().join("external.json");
    fs::write(&external, &saved).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&external, &file).unwrap();
    let reopened = SqliteStore::open(&path(&dir), contract()).await.unwrap();
    assert!(matches!(
        reopened
            .attach_publisher(SnapshotPublisher::open(&public).await.unwrap())
            .await,
        Err(Error::SnapshotFile)
    ));
    assert!(matches!(
        TemplateReader::open(&public, contract()).await,
        Err(Error::SnapshotFile)
    ));
    reopened.close().await.unwrap();
}
