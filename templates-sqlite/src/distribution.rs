use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use templates::Bundle;
use tokio::sync::broadcast;
use tokio::task::spawn_blocking;

use crate::{error::Error, snapshot::Snapshot};

const VERSION: u8 = 1;
const LIMIT: u64 = 64 * 1024 * 1024;
const NAME: &str = "templates.snapshot.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Document<B> {
    version: u8,
    pub generation: i64,
    pub bundle: B,
}

impl Document<Bundle> {
    pub fn load(directory: &Path) -> Result<Self, Error> {
        let path = directory.join(NAME);
        let fd = match rustix::fs::open(
            &path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::LOOP) => return Err(Error::SnapshotFile),
            Err(error) => return Err(io::Error::from(error).into()),
        };
        let file = File::from(fd);
        if !file.metadata()?.is_file() {
            return Err(Error::SnapshotFile);
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Error::SnapshotFile);
        }
        let doc: Self = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
        if doc.version != VERSION || doc.generation < 1 {
            return Err(Error::InvalidSnapshot);
        }
        Ok(doc)
    }

    pub fn matches(&self, snapshot: &Snapshot) -> Result<bool, Error> {
        if self.bundle.contract_id != snapshot.bundle().contract_id
            || (self.generation == snapshot.generation && &self.bundle != snapshot.bundle())
        {
            return Err(Error::InvalidSnapshot);
        }
        Ok(self.generation == snapshot.generation)
    }
}

#[derive(Debug)]
pub struct SnapshotPublisher {
    directory: Arc<Directory>,
    generation: i64,
    events: broadcast::Sender<i64>,
    pub(crate) failures: u64,
}

impl SnapshotPublisher {
    pub async fn open(directory: &Path) -> Result<Self, Error> {
        let path = directory.to_path_buf();
        let directory = spawn_blocking(move || Directory::lock(path)).await??;
        Ok(Self {
            directory: Arc::new(directory),
            generation: 0,
            events: broadcast::Sender::new(16),
            failures: 0,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<i64> {
        self.events.subscribe()
    }

    pub(crate) const fn generation(&self) -> i64 {
        self.generation
    }

    pub(crate) async fn export(&mut self, snapshot: Arc<Snapshot>) -> Result<(), Error> {
        let directory = Arc::clone(&self.directory);
        let generation = snapshot.generation;
        let result = spawn_blocking(move || directory.write(&snapshot)).await;
        match result.unwrap_or_else(|e| Err(e.into())) {
            Ok(()) => {
                if generation != self.generation() {
                    self.generation = generation;
                    let _ = self.events.send(generation);
                }
                Ok(())
            }
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                Err(error)
            }
        }
    }
}

#[derive(Debug)]
struct Directory {
    path: PathBuf,
    lock: File,
    exported: Mutex<Option<i64>>,
}

impl Directory {
    fn lock(path: PathBuf) -> Result<Self, Error> {
        if !path.is_absolute() {
            return Err(Error::SnapshotDirectory);
        }
        if let Err(error) = DirBuilder::new().mode(0o750).create(&path)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || metadata.mode() & 0o022 != 0 {
            return Err(Error::SnapshotDirectory);
        }
        let lock = File::open(&path)?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(Self {
            path,
            lock,
            exported: Mutex::new(None),
        })
    }

    fn write(&self, snapshot: &Snapshot) -> Result<(), Error> {
        let mut exported = self.exported.lock().unwrap_or_else(PoisonError::into_inner);
        let current = fs::symlink_metadata(&self.path)?;
        let locked = self.lock.metadata()?;
        if (current.dev(), current.ino()) != (locked.dev(), locked.ino())
            || current.mode() & 0o022 != 0
        {
            return Err(Error::SnapshotDirectory);
        }
        if let Some(actual) = *exported
            && actual > snapshot.generation
        {
            return Err(Error::Conflict {
                expected: snapshot.generation,
                actual,
            });
        }
        if self.needs_update(snapshot)? {
            self.replace(snapshot)?;
            *exported = None;
        }
        if *exported != Some(snapshot.generation) {
            self.lock.sync_all()?;
            *exported = Some(snapshot.generation);
        }
        Ok(())
    }

    fn needs_update(&self, snapshot: &Snapshot) -> Result<bool, Error> {
        let previous = match Document::load(&self.path) {
            Err(Error::File(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
            Err(Error::InvalidSnapshot) => return Ok(true),
            result => result?,
        };
        if previous.generation > snapshot.generation {
            return Err(Error::Conflict {
                expected: snapshot.generation,
                actual: previous.generation,
            });
        }
        Ok(!previous.matches(snapshot)?)
    }

    fn replace(&self, snapshot: &Snapshot) -> Result<(), Error> {
        let path = self.path.join(NAME);
        let temporary = NamedTempFile::new_in(&self.path)?;
        let file = temporary.as_file();
        let mut bounded = BoundedWriter {
            inner: BufWriter::new(file),
            limit: LIMIT,
            written: 0,
            exceeded: false,
        };
        let doc = Document {
            version: VERSION,
            generation: snapshot.generation,
            bundle: snapshot.bundle(),
        };
        let write_result = serde_json::to_writer(&mut bounded, &doc)
            .map_err(Error::from)
            .and_then(|()| bounded.flush().map_err(Error::from));
        let exceeded = bounded.exceeded;
        drop(bounded);
        if exceeded {
            return Err(Error::SnapshotFile);
        }
        write_result?;
        if file.metadata()?.len() > LIMIT {
            return Err(Error::SnapshotFile);
        }
        file.set_permissions(Permissions::from_mode(0o640))?;
        file.sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

struct BoundedWriter<W> {
    inner: W,
    limit: u64,
    written: u64,
    exceeded: bool,
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.written.saturating_add(buf.len() as u64);
        if next > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("snapshot exceeds size limit"));
        }
        let count = self.inner.write(buf)?;
        self.written = self.written.saturating_add(count as u64);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
