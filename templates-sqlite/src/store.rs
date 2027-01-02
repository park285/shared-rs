use std::fs::{self, DirBuilder, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError, RwLock};
use std::time::Duration;

use sqlitedb::{Db, DbPath, Migration, Options};
use templates::{Bundle, Catalog, Contract};
use tokio::sync::{Mutex, Notify};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::write::Request;
use crate::{
    distribution::SnapshotPublisher,
    error::Error,
    publication::{Operation, Publication},
    read,
    snapshot::Snapshot,
    status::Status,
};

#[cfg(test)]
mod tests;

pub const MIGRATIONS: &[Migration] = &[
    Migration::from_static(
        "0001_template_catalog.sql",
        include_str!("../migrations/0001_template_catalog.sql"),
    ),
    Migration::from_static(
        "0002_channel_scope.sql",
        include_str!("../migrations/0002_channel_scope.sql"),
    ),
];

#[derive(Clone, Debug)]
pub struct SqliteStore {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    db: Db,
    contract: Arc<Contract>,
    active: RwLock<Arc<Snapshot>>,
    writer: Mutex<Option<SnapshotPublisher>>,
    stop: Arc<Notify>,
    monitor: StdMutex<Option<JoinHandle<()>>>,
    closed: AtomicBool,
    failures: AtomicU64,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop.notify_one();
    }
}

impl SqliteStore {
    pub async fn create(
        path: &Path,
        contract: Contract,
        initial: Bundle,
        op: Operation,
    ) -> Result<Self, Error> {
        if op.expected_generation != 0 {
            return Err(Error::InvalidOperation);
        }
        let path = DbPath::try_from(path)?;
        let contract = Arc::new(contract);
        let request = prepare(Arc::clone(&contract), initial, op, None).await?;
        tokio::spawn(async move {
            let path = spawn_blocking(move || reserve(path)).await??;
            let db = match Db::open(path.clone(), Options::default()).await {
                Ok(db) => db,
                Err(error) => return Err(failed_creation(path, error.into()).await),
            };
            let result = async {
                db.migrate(MIGRATIONS).await?;
                let record = request.commit(&db).await?;
                Ok::<_, Error>(Snapshot {
                    generation: record.generation,
                    catalog: Arc::clone(&request.catalog),
                })
            }
            .await;
            match result {
                Ok(snapshot) => Ok(Self::start(db, contract, snapshot)),
                Err(error) => {
                    let _ = db.close().await;
                    Err(failed_creation(path, error).await)
                }
            }
        })
        .await?
    }

    pub async fn open(path: &Path, contract: Contract) -> Result<Self, Error> {
        let path = DbPath::try_from(path)?;
        let path = spawn_blocking(move || {
            if path.as_path().try_exists()? {
                Ok(path)
            } else {
                Err(Error::NotFound)
            }
        })
        .await??;
        let db = Db::open(path, Options::default()).await?;
        let contract = Arc::new(contract);
        let result = async {
            if !db.read(read::initialized).await? {
                return Err(Error::NotFound);
            }
            db.migrate(MIGRATIONS).await?;
            load_active(&db, Arc::clone(&contract)).await
        }
        .await;
        match result {
            Ok(snapshot) => Ok(Self::start(db, contract, snapshot)),
            Err(error) => {
                let _ = db.close().await;
                Err(error)
            }
        }
    }

    fn start(db: Db, contract: Arc<Contract>, snapshot: Snapshot) -> Self {
        let stop = Arc::new(Notify::new());
        let inner = Arc::new(Inner {
            db,
            contract,
            active: RwLock::new(Arc::new(snapshot)),
            writer: Mutex::new(None),
            stop: Arc::clone(&stop),
            monitor: StdMutex::new(None),
            closed: AtomicBool::new(false),
            failures: AtomicU64::new(0),
        });
        let handle = tokio::spawn(Self::monitor(Arc::downgrade(&inner), stop));
        *inner.monitor.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
        Self { inner }
    }

    async fn monitor(weak: std::sync::Weak<Inner>, stop: Arc<Notify>) {
        loop {
            tokio::select! {
                () = stop.notified() => break,
                () = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
            let Some(inner) = weak.upgrade() else { break };
            if inner.closed.load(Ordering::Acquire) {
                break;
            }
            let _ = Self { inner }.reconcile().await;
        }
    }

    pub async fn attach_publisher(&self, mut publisher: SnapshotPublisher) -> Result<(), Error> {
        let mut guard = self.inner.writer.lock().await;
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(sqlitedb::Error::Closed.into());
        }
        publisher.export(self.snapshot()).await?;
        *guard = Some(publisher);
        Ok(())
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(
            &self
                .inner
                .active
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    pub fn contract(&self) -> &Contract {
        &self.inner.contract
    }

    pub fn preview(&self, bundle: Bundle) -> Result<Catalog, Error> {
        Ok(self.contract().validate(bundle)?)
    }

    pub async fn publish(&self, op: Operation, bundle: Bundle) -> Result<Publication, Error> {
        self.submit(op, bundle, None).await
    }

    pub async fn rollback(&self, op: Operation, target: i64) -> Result<Publication, Error> {
        if !(1..op.expected_generation).contains(&target) {
            return Err(Error::InvalidOperation);
        }
        self.submit(op, self.bundle_at(target).await?, Some(target))
            .await
    }

    async fn submit(
        &self,
        op: Operation,
        bundle: Bundle,
        target: Option<i64>,
    ) -> Result<Publication, Error> {
        let request = prepare(Arc::clone(&self.inner.contract), bundle, op, target).await?;
        self.enqueue(request).await?
    }

    fn enqueue(&self, request: Arc<Request>) -> JoinHandle<Result<Publication, Error>> {
        let store = self.clone();
        tokio::spawn(async move {
            let mut guard = store.inner.writer.lock().await;
            let record = request.commit(&store.inner.db).await?;
            store.install(Snapshot {
                generation: record.generation,
                catalog: Arc::clone(&request.catalog),
            });
            if let Some(publisher) = guard.as_mut() {
                let _ = publisher.export(store.snapshot()).await;
            }
            Ok(record)
        })
    }

    fn install(&self, snapshot: Snapshot) {
        let mut incoming = Arc::new(snapshot);
        let mut active = self
            .inner
            .active
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if incoming.generation > active.generation {
            std::mem::swap(&mut *active, &mut incoming);
        }
    }

    pub async fn history(
        &self,
        before: Option<i64>,
        limit: u16,
    ) -> Result<Vec<Publication>, Error> {
        self.inner
            .db
            .read(move |conn| read::history(conn, before, limit))
            .await
    }

    pub async fn operation(&self, id: &str) -> Result<Option<Publication>, Error> {
        let id = id.to_owned();
        self.inner
            .db
            .read(move |conn| Ok(read::operation(conn, &id)?.map(|(record, _)| record)))
            .await
    }

    pub async fn bundle_at(&self, generation: i64) -> Result<Bundle, Error> {
        let (_, bundle) = self
            .inner
            .db
            .read(move |conn| read::load(conn, Some(generation)))
            .await?;
        Ok(bundle)
    }

    pub async fn status(&self) -> Result<Status, Error> {
        let guard = self.inner.writer.lock().await;
        Ok(Status {
            stored_generation: self.inner.db.read(read::current).await?,
            applied_generation: self.snapshot().generation,
            reconcile_failures: self.inner.failures.load(Ordering::Relaxed),
            exported_generation: guard.as_ref().map(SnapshotPublisher::generation),
            export_failures: guard.as_ref().map_or(0, |publisher| publisher.failures),
        })
    }

    pub async fn reconcile(&self) -> Result<(), Error> {
        let mut guard = self.inner.writer.lock().await;
        self.refresh().await.inspect_err(|_| {
            self.inner.failures.fetch_add(1, Ordering::Relaxed);
        })?;
        if let Some(publisher) = guard.as_mut() {
            publisher.export(self.snapshot()).await?;
        }
        Ok(())
    }

    async fn refresh(&self) -> Result<(), Error> {
        let actual = self.inner.db.read(read::current).await?;
        let expected = self.snapshot().generation;
        if actual < expected {
            return Err(Error::Conflict { expected, actual });
        }
        if actual > expected {
            self.install(load_active(&self.inner.db, Arc::clone(&self.inner.contract)).await?);
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<(), Error> {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.stop.notify_one();
        let monitor = self
            .inner
            .monitor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(monitor) = monitor {
            let _ = monitor.await;
        }
        let mut guard = self.inner.writer.lock().await;
        *guard = None;
        Ok(self.inner.db.close().await?)
    }
}

async fn failed_creation(path: DbPath, error: Error) -> Error {
    if keeps_database(&error) {
        return error;
    }
    let cleaned = spawn_blocking(move || cleanup_reserved(path.as_path())).await;
    if let Err(cleanup) = cleaned.map_err(Error::from).flatten() {
        tracing::warn!(
            error = %cleanup,
            "templates-sqlite: reserved database files were not removed"
        );
    }
    error
}

const fn keeps_database(error: &Error) -> bool {
    match error {
        Error::CommitUnknown { .. } | Error::Conflict { .. } | Error::OperationConflict => true,
        Error::Database(source) => database_in_use(source),
        Error::Template(_)
        | Error::Sql(_)
        | Error::File(_)
        | Error::NotFound
        | Error::InvalidOperation
        | Error::Encode(_)
        | Error::InvalidSnapshot
        | Error::SnapshotFile
        | Error::SnapshotDirectory
        | Error::Task(_)
        | Error::Expired => false,
    }
}

const fn database_in_use(error: &sqlitedb::Error) -> bool {
    match error {
        sqlitedb::Error::InUse => true,
        sqlitedb::Error::Options(_)
        | sqlitedb::Error::InvalidPath(_)
        | sqlitedb::Error::Io { .. }
        | sqlitedb::Error::NotDirectory(_)
        | sqlitedb::Error::SharedDirectory { .. }
        | sqlitedb::Error::Settings(_)
        | sqlitedb::Error::Sqlite { .. }
        | sqlitedb::Error::Migrations(_)
        | sqlitedb::Error::MigrationFailed { .. }
        | sqlitedb::Error::MigrationDrift { .. }
        | sqlitedb::Error::UnknownMigration { .. }
        | sqlitedb::Error::ForeignKeyViolation { .. }
        | sqlitedb::Error::CheckpointIncomplete { .. }
        | sqlitedb::Error::Deadline
        | sqlitedb::Error::Closed
        | sqlitedb::Error::Shutdown
        | sqlitedb::Error::Joined(_) => false,
    }
}

fn cleanup_reserved(path: &Path) -> Result<(), Error> {
    let mut removed = Ok(());
    for suffix in ["", "-wal", "-shm", ".lock"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if let Err(error) = fs::remove_file(file)
            && error.kind() != ErrorKind::NotFound
        {
            removed = removed.and(Err(error.into()));
        }
    }
    removed
}

fn reserve(path: DbPath) -> Result<DbPath, Error> {
    let directory = path.as_path().parent().ok_or(Error::NotFound)?;
    if let Err(error) = DirBuilder::new().mode(0o700).create(directory)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let mode = fs::metadata(directory)?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(sqlitedb::Error::SharedDirectory {
            path: directory.into(),
            mode,
        }
        .into());
    }
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path.as_path())?;
    Ok(path)
}

async fn load_active(db: &Db, contract: Arc<Contract>) -> Result<Snapshot, Error> {
    let (generation, bundle) = db.read(|conn| read::load(conn, None)).await?;
    let catalog = spawn_blocking(move || contract.validate(bundle)).await??;
    Ok(Snapshot {
        generation,
        catalog: Arc::new(catalog),
    })
}

async fn prepare(
    contract: Arc<Contract>,
    bundle: Bundle,
    op: Operation,
    target: Option<i64>,
) -> Result<Arc<Request>, Error> {
    spawn_blocking(move || {
        Ok(Arc::new(Request::new(
            op,
            target,
            contract.validate(bundle)?,
        )?))
    })
    .await?
}
