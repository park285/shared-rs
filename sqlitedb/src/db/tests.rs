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

use super::{Db, Owner, Role};
use crate::{DbPath, Error, Options, WriteOptions};

pub fn db_path(dir: &TempDir) -> DbPath {
    DbPath::try_from(dir.path().join("state").join("state.db")).expect("db path")
}

pub fn options() -> Options {
    Options {
        read_connections: 2,
        connection_max_idle: Duration::from_secs(60),
        busy_timeout: Duration::from_secs(2),
        journal_size_limit: 8 << 20,
        checkpoint_interval: Duration::from_secs(3600),
    }
}

pub async fn open(path: &DbPath, options: &Options) -> Db<Owner> {
    Db::<Owner>::open(path.clone(), options.clone())
        .await
        .expect("open")
}

pub async fn exec<R: Role>(db: &Db<R>, sql: &'static str) {
    db.write(WriteOptions::default(), move |transaction| {
        transaction.execute_batch(sql)
    })
    .await
    .expect(sql);
}

pub async fn query<R: Role, T: FromSql + Send + 'static>(db: &Db<R>, sql: String) -> T {
    db.read(move |connection| Ok::<T, Error>(connection.query_row(&sql, [], |row| row.get(0))?))
        .await
        .expect("query")
}

pub async fn count<R: Role>(db: &Db<R>, table: &str) -> i64 {
    query(db, format!("SELECT count(*) FROM {table}")).await
}

pub struct Snapshot {
    pub taken: oneshot::Receiver<i64>,
    pub release: mpsc::Sender<()>,
    pub task: JoinHandle<Result<i64, Error>>,
}

pub fn hold_snapshot<R: Role + 'static>(db: &Arc<Db<R>>) -> Snapshot {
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
