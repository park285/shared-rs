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

use super::backup::Names;
use super::maintenance::Trigger;
use super::perm::{self, FILE_MODE};
use super::stdout::{CLOSE_TIMEOUT, Stopped};
use super::{ARCHIVE_DIR, COMPRESS_SUFFIX, Clock, Counters, dir_of, lock};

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
    lane: Arc<FileLane>,
    ledger: Arc<Mutex<FileLedger>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    stopped: Stopped,
}

impl FileQueue {
    pub fn start(lane: FileLane) -> io::Result<Self> {
        let lane = Arc::new(lane);
        let (sender, receiver) = mpsc::sync_channel::<Bytes>(FILE_QUEUE_DEPTH);
        let (stopped, waiter) = mpsc::sync_channel(1);
        let ledger = Arc::new(Mutex::new(FileLedger {
            sender: Some(sender),
            unsettled: 0,
            abandoned: false,
        }));
        let owned_lane = Arc::clone(&lane);
        let owned_ledger = Arc::clone(&ledger);
        let writer = thread::Builder::new()
            .name("log-file".to_owned())
            .spawn(move || run_writer(&owned_lane, &owned_ledger, &receiver, &stopped))?;
        Ok(Self {
            lane,
            ledger,
            writer: Mutex::new(Some(writer)),
            stopped: Stopped::from_receiver(waiter),
        })
    }

    #[cfg(all(test, not(shuttle)))]
    pub fn path(&self) -> &Path {
        self.lane.path()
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
            self.lane
                .counters
                .file_dropped
                .fetch_add(1, Ordering::Relaxed);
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
            self.lane
                .counters
                .file_dropped
                .fetch_add(dropped, Ordering::Relaxed);
        }
    }
}

fn run_writer(
    lane: &FileLane,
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

fn write_and_settle(lane: &FileLane, ledger: &Mutex<FileLedger>, bytes: &[u8]) -> bool {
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
    active: Mutex<Active>,
    trigger: Arc<Trigger>,
    counters: Arc<Counters>,
    clock: Arc<dyn Clock>,
}

#[derive(Debug, Default)]
struct Active {
    file: Option<File>,
    size: u64,
}

#[derive(Debug)]
pub struct Settings {
    pub path: PathBuf,
    pub max_bytes: u64,
    pub trigger: Arc<Trigger>,
    pub counters: Arc<Counters>,
    pub clock: Arc<dyn Clock>,
}

impl FileLane {
    pub fn new(settings: Settings) -> Self {
        Self {
            names: Names::of(&base_name(&settings.path)),
            path: settings.path,
            max_bytes: settings.max_bytes,
            active: Mutex::new(Active::default()),
            trigger: settings.trigger,
            counters: settings.counters,
            clock: settings.clock,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, line: &[u8]) {
        let mut active = lock(&self.active);
        let outcome = self.write_locked(&mut active, line);
        drop(active);
        match outcome {
            Ok(false) => {}
            Ok(true) => self.trigger.fire(),
            Err(_) => {
                self.counters
                    .file_write_failed
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn write_locked(&self, active: &mut Active, line: &[u8]) -> io::Result<bool> {
        let length = line.len() as u64;
        if length > self.max_bytes {
            return Err(io::Error::other(format!(
                "write length {length} exceeds maximum file size {}",
                self.max_bytes
            )));
        }
        let mut maintain = if active.file.is_none() {
            self.open_existing_or_new(active, length)?;
            true
        } else {
            false
        };
        if active.size.saturating_add(length) > self.max_bytes {
            active.size = current_size(active)?;
            if active.size.saturating_add(length) > self.max_bytes {
                self.rotate(active)?;
                maintain = true;
            }
        }
        let file = active
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file is not open"))?;
        file.write_all(line)?;
        active.size += length;
        Ok(maintain)
    }

    fn open_existing_or_new(&self, active: &mut Active, length: u64) -> io::Result<()> {
        let observed = match fs::symlink_metadata(&self.path) {
            Ok(observed) => observed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return self.open_new(active),
            Err(error) => return Err(error),
        };
        if observed.len().saturating_add(length) > self.max_bytes {
            return self.rotate(active);
        }
        match open_append(&self.path, &observed) {
            Ok(file) => {
                active.file = Some(file);
                active.size = observed.len();
                Ok(())
            }
            Err(_) => self.open_new(active),
        }
    }

    fn rotate(&self, active: &mut Active) -> io::Result<()> {
        active.file = None;
        self.open_new(active)
    }

    fn open_new(&self, active: &mut Active) -> io::Result<()> {
        match fs::symlink_metadata(&self.path) {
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
        active.file = Some(file);
        active.size = 0;
        Ok(())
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

fn current_size(active: &Active) -> io::Result<u64> {
    active
        .file
        .as_ref()
        .map_or(Ok(0), |file| file.metadata().map(|meta| meta.len()))
}

fn open_append(path: &Path, observed: &fs::Metadata) -> io::Result<File> {
    let file = OpenOptions::new().append(true).open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || opened.dev() != observed.dev() || opened.ino() != observed.ino() {
        return Err(io::Error::other("log path changed while opening"));
    }
    Ok(file)
}

pub fn base_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}
