use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::sync::Mutex;
use crate::sync::atomic::Ordering;
use crate::sync::mpsc::{self, SyncSender};
use crate::sync::thread::{self, JoinHandle};
use std::time::Duration;

use bytes::Bytes;
use jiff::Timestamp;

use rustix::fs::{Mode, OFlags};

use super::backup::{ARCHIVE_DIR, COMPRESS_SUFFIX, Names, dir_of};
use super::lanes::{CLOSE_TIMEOUT, Counters, Stopped};
use super::maintenance::Trigger;
use super::perm::{self, FILE_MODE};
use super::{mutex::lock, state::Clock};

#[cfg(test)]
mod tests;

const NAME_ATTEMPTS: u32 = 1000;
pub const FILE_QUEUE_DEPTH: usize = 256;

type Sender = SyncSender<Bytes>;

#[derive(Debug)]
struct FileLedger {
    sender: Option<Sender>,
    unsettled: u64,
    abandoned: bool,
}

#[derive(Debug)]
pub struct FileQueue {
    counters: Arc<Counters>,
    ledger: Arc<Mutex<FileLedger>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    stopped: Stopped,
    #[cfg(all(test, not(shuttle)))]
    path: PathBuf,
}

impl FileQueue {
    pub fn start(mut lane: FileLane) -> io::Result<Self> {
        let counters = Arc::clone(&lane.counters);
        #[cfg(all(test, not(shuttle)))]
        let path = lane.path.clone();
        let (sender, receiver) = mpsc::sync_channel::<Bytes>(FILE_QUEUE_DEPTH);
        let (stopped, waiter) = mpsc::sync_channel(1);
        let ledger = Arc::new(Mutex::new(FileLedger {
            sender: Some(sender),
            unsettled: 0,
            abandoned: false,
        }));
        let owned_ledger = Arc::clone(&ledger);
        let writer = thread::Builder::new()
            .name("log-file".to_owned())
            .spawn(move || run_writer(&mut lane, &owned_ledger, &receiver, &stopped))?;
        Ok(Self {
            counters,
            ledger,
            writer: Mutex::new(Some(writer)),
            stopped: Stopped::from_receiver(waiter),
            #[cfg(all(test, not(shuttle)))]
            path,
        })
    }

    #[cfg(all(test, not(shuttle)))]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn send(&self, line: Bytes) {
        let mut ledger = lock(&self.ledger);
        let accepted = if !ledger.abandoned
            && let Some(sender) = ledger.sender.as_ref()
            && sender.try_send(line).is_ok()
        {
            ledger.unsettled += 1;
            true
        } else {
            false
        };
        drop(ledger);
        if !accepted {
            self.counters.file_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn close(&self) {
        let mut writer = lock(&self.writer);
        drop(lock(&self.ledger).sender.take());
        if let Some(writer) = writer.take() {
            if self.stopped.wait(CLOSE_TIMEOUT) {
                writer.join().ok();
            } else {
                self.abandon();
            }
        }
    }

    fn abandon(&self) {
        let mut ledger = lock(&self.ledger);
        if ledger.abandoned {
            return;
        }
        ledger.abandoned = true;
        let dropped = std::mem::take(&mut ledger.unsettled);
        drop(ledger);
        if dropped > 0 {
            self.counters
                .file_dropped
                .fetch_add(dropped, Ordering::Relaxed);
        }
    }
}

fn run_writer(
    lane: &mut FileLane,
    ledger: &Mutex<FileLedger>,
    receiver: &mpsc::Receiver<Bytes>,
    stopped: &SyncSender<()>,
) {
    for line in receiver {
        if !write_and_settle(lane, ledger, &line) {
            break;
        }
    }
    stopped.try_send(()).ok();
}

fn write_and_settle(lane: &mut FileLane, ledger: &Mutex<FileLedger>, bytes: &[u8]) -> bool {
    if lock(ledger).abandoned {
        return false;
    }
    lane.write(bytes);
    let mut guard = lock(ledger);
    if guard.abandoned {
        return false;
    }
    guard.unsettled = guard.unsettled.saturating_sub(1);
    true
}

impl Drop for FileQueue {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug)]
pub struct FileLane {
    path: PathBuf,
    names: Names,
    max_bytes: u64,
    file: Option<File>,
    size: u64,
    trigger: Arc<Trigger>,
    counters: Arc<Counters>,
    clock: Arc<dyn Clock>,
}

impl FileLane {
    pub fn new(
        path: PathBuf,
        max_bytes: u64,
        trigger: Arc<Trigger>,
        counters: Arc<Counters>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            names: Names::for_path(&path),
            path,
            max_bytes,
            file: None,
            size: 0,
            trigger,
            counters,
            clock,
        }
    }

    pub fn write(&mut self, line: &[u8]) {
        match self.append(line) {
            Ok(false) => {}
            Ok(true) => self.trigger.fire(),
            Err(_) => {
                self.counters
                    .file_write_failed
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn append(&mut self, line: &[u8]) -> io::Result<bool> {
        let length = line.len() as u64;
        if length > self.max_bytes {
            return Err(io::Error::other(format!(
                "write length {length} exceeds maximum file size {}",
                self.max_bytes
            )));
        }
        let mut maintain = if self.file.is_none() {
            self.open_existing_or_new(length)?;
            true
        } else {
            false
        };
        if self.size.saturating_add(length) > self.max_bytes {
            self.size = self.current_size()?;
            if self.size.saturating_add(length) > self.max_bytes {
                self.rotate()?;
                maintain = true;
            }
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file is not open"))?;
        file.lock_shared()?;
        let written = file.write_all(line);
        let unlocked = file.unlock();
        written?;
        unlocked?;
        self.size += length;
        Ok(maintain)
    }

    fn open_existing_or_new(&mut self, length: u64) -> io::Result<()> {
        let observed = match fs::symlink_metadata(&self.path) {
            Ok(observed) => observed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return self.open_new(),
            Err(error) => return Err(error),
        };
        if observed.len().saturating_add(length) > self.max_bytes {
            return self.rotate();
        }
        match open_append(&self.path, &observed) {
            Ok(file) => {
                self.file = Some(file);
                self.size = observed.len();
                Ok(())
            }
            Err(_) => self.open_new(),
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        self.open_new()
    }

    fn open_new(&mut self) -> io::Result<()> {
        match fs::symlink_metadata(&self.path) {
            Ok(observed) if observed.is_file() => {
                let _shared = share_writable(open_append(&self.path, &observed))?;
                fs::rename(&self.path, self.free_backup()?)?;
            }
            Ok(_) => fs::rename(&self.path, self.free_backup()?)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let file = match create(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                perm::ensure_dir(dir_of(&self.path))?;
                create(&self.path)?
            }
            created => created?,
        };
        self.file = Some(file);
        self.size = 0;
        Ok(())
    }

    fn current_size(&self) -> io::Result<u64> {
        self.file
            .as_ref()
            .map_or(Ok(0), |file| file.metadata().map(|meta| meta.len()))
    }

    fn free_backup(&self) -> io::Result<PathBuf> {
        let dir = dir_of(&self.path);
        let mut at = Timestamp::try_from(self.clock.now()).unwrap_or(Timestamp::UNIX_EPOCH);
        for _ in 0..NAME_ATTEMPTS {
            let name = self.names.backup(at);
            if !taken(dir, &name) {
                return Ok(dir.join(name));
            }
            at = at.checked_add(Duration::from_millis(1)).unwrap_or(at);
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free log backup name",
        ))
    }
}

fn create(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(FILE_MODE))?;
    Ok(file)
}

fn taken(dir: &Path, name: &str) -> bool {
    let compressed = format!("{name}{COMPRESS_SUFFIX}");
    [
        dir.join(name),
        dir.join(&compressed),
        dir.join(ARCHIVE_DIR).join(&compressed),
    ]
    .iter()
    .any(|path| fs::symlink_metadata(path).is_ok())
}

fn share_writable(opened: io::Result<File>) -> io::Result<Option<File>> {
    match opened {
        Ok(file) => {
            file.lock_shared()?;
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_append(path: &Path, observed: &fs::Metadata) -> io::Result<File> {
    let flags = OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty()).map_err(io::Error::from)?;
    let file = File::from(fd);
    let opened = file.metadata()?;
    if !opened.is_file() || opened.dev() != observed.dev() || opened.ino() != observed.ino() {
        return Err(io::Error::other("log path changed while opening"));
    }
    Ok(file)
}
