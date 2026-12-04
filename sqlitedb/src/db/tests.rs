mod close;
mod maintenance;
mod migrate;
mod open;
mod write;

use std::sync::{Arc, mpsc};
use std::time::Duration;

use rusqlite::types::FromSql;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::Db;
use crate::{Error, Options, WriteOptions};

pub fn options(dir: &TempDir) -> Options {
    Options {
        path: dir.path().join("state").join("state.db"),
        read_connections: 2,
        connection_max_idle: Duration::from_secs(60),
        busy_timeout: Duration::from_secs(2),
        journal_size_limit: 8 << 20,
        checkpoint_interval: Duration::from_secs(3600),
    }
}

pub async fn open(options: &Options) -> Db {
    Db::open(options.clone()).await.expect("open")
}

pub async fn exec(db: &Db, sql: &'static str) {
    db.write(WriteOptions::default(), move |transaction| {
        transaction.execute_batch(sql)
    })
    .await
    .expect(sql);
}

pub async fn query<T: FromSql + Send + 'static>(db: &Db, sql: String) -> T {
    db.read(move |connection| Ok::<T, Error>(connection.query_row(&sql, [], |row| row.get(0))?))
        .await
        .expect("query")
}

pub async fn count(db: &Db, table: &str) -> i64 {
    query(db, format!("SELECT count(*) FROM {table}")).await
}

pub struct Snapshot {
    pub taken: oneshot::Receiver<i64>,
    pub release: mpsc::Sender<()>,
    pub task: JoinHandle<Result<i64, Error>>,
}

pub fn hold_snapshot(db: &Arc<Db>) -> Snapshot {
    let (taken_sender, taken) = oneshot::channel();
    let (release, released) = mpsc::channel::<()>();
    let db = Arc::clone(db);
    let task = tokio::spawn(async move {
        db.read(move |connection| {
            let snapshot = connection.unchecked_transaction()?;
            let rows: i64 = snapshot.query_row("SELECT count(*) FROM t", [], |row| row.get(0))?;
            let _ = taken_sender.send(rows);
            let _ = released.recv();
            Ok(rows)
        })
        .await
    });
    Snapshot {
        taken,
        release,
        task,
    }
}

impl Snapshot {
    pub async fn finish(self) -> Option<i64> {
        let _ = self.release.send(());
        self.task.await.expect("snapshot reader").ok()
    }
}
