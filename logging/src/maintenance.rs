use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::write::GzEncoder;
use time::OffsetDateTime;

use super::backup::Names;
use super::file::base_name;
use super::{COMPRESS_SUFFIX, archive, dir_of, lock};

pub const PERIOD: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

#[derive(Debug, Default)]
pub struct Trigger {
    sender: Mutex<Option<SyncSender<()>>>,
}

impl Trigger {
    pub fn fire(&self) {
        if let Some(sender) = lock(&self.sender).as_ref() {
            sender.try_send(()).ok();
        }
    }

    pub fn close(&self) {
        drop(lock(&self.sender).take());
    }
}

#[derive(Clone)]
pub struct Plan {
    pub path: PathBuf,
    pub max_backups: u64,
    pub max_age_days: u64,
    pub compress: bool,
    pub clock: fn() -> SystemTime,
}

pub struct Worker {
    pub trigger: Arc<Trigger>,
    pub handle: JoinHandle<()>,
}

pub fn spawn(plan: Plan) -> io::Result<Worker> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let handle = thread::Builder::new()
        .name("log-maintenance".to_owned())
        .spawn(move || run(&receiver, &plan))?;
    let trigger = Trigger {
        sender: Mutex::new(Some(sender)),
    };
    Ok(Worker {
        trigger: Arc::new(trigger),
        handle,
    })
}

fn run(receiver: &Receiver<()>, plan: &Plan) {
    loop {
        match receiver.recv_timeout(PERIOD) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => plan.run_once(),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl Plan {
    pub fn run_once(&self) {
        if let Err(error) = self.mill() {
            eprintln!(
                "log backup cleanup warning: path={} err={error}",
                self.path.display()
            );
        }
        if self.compress
            && let Err(error) = archive::move_and_prune(self)
        {
            eprintln!(
                "log archive warning: path={} err={error}",
                self.path.display()
            );
        }
    }

    pub fn names(&self) -> Names {
        Names::of(&base_name(&self.path))
    }

    pub fn dir(&self) -> &Path {
        dir_of(&self.path)
    }

    pub fn cutoff(&self) -> Option<OffsetDateTime> {
        if self.max_age_days == 0 {
            return None;
        }
        let age = DAY.checked_mul(u32::try_from(self.max_age_days).ok()?)?;
        let at = (self.clock)().checked_sub(age)?;
        let nanos = match at.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => i128::try_from(after.as_nanos()).ok()?,
            Err(before) => -i128::try_from(before.duration().as_nanos()).ok()?,
        };
        OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
    }

    pub fn mill(&self) -> io::Result<()> {
        let names = self.names();
        let mut files = backups(self.dir(), &names)?;
        let mut remove = self.over_limit(&mut files);
        if let Some(cutoff) = self.cutoff() {
            let (old, kept): (Vec<_>, Vec<_>) =
                files.into_iter().partition(|file| file.at < cutoff);
            remove.extend(old);
            files = kept;
        }
        let removed = remove
            .iter()
            .map(|file| fs::remove_file(self.dir().join(&file.name)));
        let compressed = files
            .iter()
            .filter(|file| self.compress && !file.compressed && file.regular)
            .map(|file| compress(&self.dir().join(&file.name)));
        let mut outcome = Ok(());
        for step in removed.chain(compressed) {
            if outcome.is_ok() {
                outcome = step;
            }
        }
        outcome
    }

    fn over_limit(&self, files: &mut Vec<Backup>) -> Vec<Backup> {
        let limit = usize::try_from(self.max_backups).unwrap_or(usize::MAX);
        if limit == 0 || limit >= files.len() {
            return Vec::new();
        }
        let mut preserved = HashSet::new();
        let mut remove = Vec::new();
        let mut kept = Vec::new();
        for file in files.drain(..) {
            preserved.insert(file.stem().to_owned());
            if preserved.len() > limit {
                remove.push(file);
            } else {
                kept.push(file);
            }
        }
        *files = kept;
        remove
    }
}

#[derive(Debug, Clone)]
pub struct Backup {
    pub name: String,
    pub at: OffsetDateTime,
    compressed: bool,
    regular: bool,
}

impl Backup {
    fn stem(&self) -> &str {
        self.name
            .strip_suffix(COMPRESS_SUFFIX)
            .unwrap_or(&self.name)
    }
}

pub struct Entry {
    pub name: String,
    pub kind: fs::FileType,
}

pub fn sorted_entries(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if let Ok(name) = entry.file_name().into_string() {
            entries.push(Entry { name, kind });
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

fn backups(dir: &Path, names: &Names) -> io::Result<Vec<Backup>> {
    let compressed_ext = format!("{}{COMPRESS_SUFFIX}", names.ext());
    let mut files = Vec::new();
    for Entry { name, kind } in sorted_entries(dir)? {
        if kind.is_dir() {
            continue;
        }
        let parsed = names
            .parse(&name, names.ext())
            .map(|at| (at, false))
            .or_else(|| names.parse(&name, &compressed_ext).map(|at| (at, true)));
        if let Some((at, compressed)) = parsed {
            files.push(Backup {
                name,
                at,
                compressed,
                regular: kind.is_file(),
            });
        }
    }
    files.sort_by_key(|file| Reverse(file.at));
    Ok(files)
}

pub fn compress(source: &Path) -> io::Result<()> {
    let mut target = source.as_os_str().to_owned();
    target.push(COMPRESS_SUFFIX);
    let target = PathBuf::from(target);
    let mut input = File::open(source)?;
    let meta = input.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("log backup is not a regular file"));
    }
    match fs::symlink_metadata(&target) {
        Ok(existing) if existing.is_dir() => {
            return Err(io::Error::other(
                "compressed log backup path is a directory",
            ));
        }
        Ok(_) => fs::remove_file(&target)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mode = meta.mode() & 0o777;
    let output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&target)?;
    let written = gzip(&mut input, output, mode);
    if let Err(error) = written {
        fs::remove_file(&target).ok();
        return Err(error);
    }
    drop(input);
    fs::remove_file(source)
}

fn gzip(input: &mut File, output: File, mode: u32) -> io::Result<()> {
    output.set_permissions(fs::Permissions::from_mode(mode))?;
    let mut encoder = GzEncoder::new(output, Compression::default());
    io::copy(input, &mut encoder)?;
    let mut output = encoder.finish()?;
    output.flush()?;
    output.sync_all()
}
