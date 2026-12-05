use std::ffi::OsString;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::{count, exec, hold_snapshot, open, options};
use crate::{Db, Error, WriteError, WriteOptions};

#[tokio::test]
async fn close_truncates_the_wal() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    let db = open(&options).await;
    exec(&db, "CREATE TABLE t (v BLOB) STRICT").await;
    for _ in 0..50 {
        exec(&db, "INSERT INTO t VALUES (randomblob(4096))").await;
    }
    let mut wal = OsString::from(options.path.as_os_str());
    wal.push("-wal");
    let size = || fs::metadata(&wal).ok().map(|metadata| metadata.len());
    let guest = Db::attach(options.clone()).await.expect("attach");
    let before = size();
    db.close().await.expect("close");
    let after = size();
    guest.close().await.expect("close guest");
    assert_eq!((before.is_some_and(|len| len > 0), after), (true, Some(0)));
}

#[tokio::test]
async fn close_does_not_wait_for_attached_readers() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    let owner = open(&options).await;
    exec(
        &owner,
        "CREATE TABLE t (v INTEGER) STRICT; INSERT INTO t VALUES (1)",
    )
    .await;
    let guest = Arc::new(Db::attach(options.clone()).await.expect("attach"));
    let mut snapshot = hold_snapshot(&guest);
    let seen = (&mut snapshot.taken).await.expect("snapshot");
    exec(&owner, "INSERT INTO t VALUES (2)").await;
    let started = Instant::now();
    let closed = owner.close().await;
    let waited = started.elapsed();
    let read = snapshot.finish().await;
    assert!(
        closed.is_ok() && waited < Duration::from_secs(1),
        "{closed:?} {waited:?}"
    );
    assert_eq!((seen, read, count(&guest, "t").await), (1, Some(1), 2));
    guest.close().await.expect("close guest");
}

#[tokio::test]
async fn close_reports_readers_this_process_left_open() {
    let dir = TempDir::new().expect("dir");
    let owner = Arc::new(open(&options(&dir)).await);
    exec(
        &owner,
        "CREATE TABLE t (v INTEGER) STRICT; INSERT INTO t VALUES (1)",
    )
    .await;
    let mut snapshot = hold_snapshot(&owner);
    (&mut snapshot.taken).await.expect("snapshot");
    exec(&owner, "INSERT INTO t VALUES (2)").await;
    let started = Instant::now();
    let closed = owner.close().await;
    let waited = started.elapsed();
    snapshot.finish().await;
    assert!(
        matches!(closed, Err(Error::CheckpointIncomplete { readers: 1 }))
            && waited < Duration::from_secs(1),
        "{closed:?} {waited:?}"
    );
}

#[tokio::test]
async fn a_closed_database_rejects_work() {
    let dir = TempDir::new().expect("dir");
    let db = open(&options(&dir)).await;
    db.close().await.expect("close");
    let written = db
        .write(WriteOptions::default(), |_| Ok::<_, &str>(()))
        .await;
    let read = db.read(|_| Ok::<_, Error>(())).await;
    let closed_again = db.close().await;
    assert!(
        matches!(written, Err(WriteError::NotStarted(Error::Closed)))
            && matches!(read, Err(Error::Closed))
            && matches!(closed_again, Err(Error::Closed))
    );
}

fn hold_writer(
    db: &Arc<Db>,
    held: Duration,
) -> (oneshot::Receiver<()>, tokio::task::JoinHandle<()>) {
    let (entered, started) = oneshot::channel();
    let db = Arc::clone(db);
    let task = tokio::spawn(async move {
        db.write(WriteOptions::default(), move |_| {
            entered.send(()).expect("entered");
            std::thread::sleep(held);
            Ok::<_, &str>(())
        })
        .await
        .expect("held write");
    });
    (started, task)
}

async fn reopen(options: &crate::Options) -> Result<Db, Error> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match Db::open(options.clone()).await {
            Err(Error::InUse) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

#[tokio::test]
async fn a_dropped_close_still_finishes() {
    let dir = TempDir::new().expect("dir");
    let options = options(&dir);
    let db = Arc::new(open(&options).await);
    let (started, holder) = hold_writer(&db, Duration::from_millis(300));
    started.await.expect("started");
    let abandoned = tokio::time::timeout(Duration::from_millis(50), db.close())
        .await
        .is_err();
    holder.await.expect("holder");
    let reopened = reopen(&options).await;
    assert!(
        abandoned && reopened.is_ok(),
        "{abandoned} {:?}",
        reopened.err()
    );
}

#[tokio::test]
async fn close_counts_only_reader_connections_still_in_use() {
    let dir = TempDir::new().expect("dir");
    let db = open(&options(&dir)).await;
    let readers = &db.inner.readers;
    let permit = readers.admit().await.expect("admit");
    let read = readers.run(|connection| {
        Ok::<i64, Error>(connection.query_row("SELECT 1", [], |row| row.get(0))?)
    });
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        readers.run(|_| -> Result<(), Error> { panic!("reader panicked") })
    }));
    let in_use = readers.close();
    drop(permit);
    assert_eq!((read.ok(), panicked.is_err(), in_use), (Some(1), true, 0));
    db.close().await.expect("close");
}

#[tokio::test]
async fn an_admitted_read_does_not_open_a_connection_after_close() {
    let dir = TempDir::new().expect("dir");
    let db = open(&options(&dir)).await;
    let readers = &db.inner.readers;
    let permit = readers.admit().await.expect("admit");
    readers.close();
    let read = readers.run(|_| Ok::<(), Error>(()));
    drop(permit);
    assert!(
        matches!(read, Err(Error::Closed)) && readers.open_count() == 0,
        "{read:?}"
    );
    db.close().await.expect("close");
}

#[tokio::test]
async fn work_arriving_while_close_waits_is_refused() {
    let dir = TempDir::new().expect("dir");
    let db = Arc::new(open(&options(&dir)).await);
    let (started, holder) = hold_writer(&db, Duration::from_millis(300));
    started.await.expect("started");
    let closing = db.close();
    tokio::pin!(closing);
    let waiting = tokio::time::timeout(Duration::from_millis(20), &mut closing)
        .await
        .is_err();
    let read = db.read(|_| Ok::<_, Error>(())).await;
    let written = db
        .write(WriteOptions::default(), |_| Ok::<_, &str>(()))
        .await;
    holder.await.expect("holder");
    let closed = closing.await;
    assert!(
        waiting
            && matches!(read, Err(Error::Closed))
            && matches!(written, Err(WriteError::NotStarted(Error::Closed)))
            && closed.is_ok(),
        "{read:?} {closed:?}"
    );
}
