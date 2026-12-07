mod archive;
mod backup;
mod file;
mod json;
mod layer;
mod maintenance;
mod perm;
mod record;
mod redact;
mod span;
mod state;
mod stdout;
mod sync;
#[cfg(test)]
mod tests;
mod zone;

use std::env;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use sync::thread::JoinHandle;
use sync::{Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use jiff::tz::TimeZone;
use tracing::Level;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::Registry;
use tracing_subscriber::layer::{Layered, SubscriberExt};

use file::{FileLane, FileQueue, Settings};
use layer::Lanes;
use maintenance::{Plan, Trigger};
use record::{Entry, Header, JsonMerger, encode_integer};
use state::{Counters, Stamp};
use stdout::{CLOSE_TIMEOUT, StdoutLane, Stopped};

pub use layer::JsonLayer;
pub use perm::PermError;
pub use redact::redact_diagnostic;
pub use state::{Clock, SystemClock};
pub use zone::ZoneError;

const ARCHIVE_DIR: &str = "archive";
const COMPRESS_SUFFIX: &str = ".gz";
const MEGABYTE: u64 = 1024 * 1024;
const STARTUP: &str = "file_logging_enabled";
const LANE_FAILED: &str = "stdout lane write failed";
const ENABLE: &str = "logging: enable file logging with stdout";

pub type Subscriber = Layered<JsonLayer, Registry>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub privacy_keys: &'static [&'static str],
    pub dotted_groups: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub level: LogLevel,
    pub dir: Option<PathBuf>,
    pub file: String,
    pub max_size_mb: u64,
    pub max_backups: u64,
    pub max_age_days: u64,
    pub compress: bool,
    pub policy: Policy,
}

static INSTALLED: OnceLock<Arc<Counters>> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub stdout_dropped: u64,
    pub stdout_truncated: u64,
    pub file_write_failed: u64,
    pub file_dropped: u64,
}

pub fn stats() -> Stats {
    INSTALLED
        .get()
        .map_or_else(Stats::default, |counters| counters.snapshot())
}

fn summary_line(stamp: &Stamp, msg: &str, dropped: u64, truncated: u64) -> Bytes {
    let time = stamp.text();
    let (d_val, d_slot) = encode_integer("dropped", dropped, stamp.policy);
    let (t_val, t_slot) = encode_integer("truncated", truncated, stamp.policy);
    let entries = [
        Entry {
            name: "dropped",
            value: d_val,
            capture: d_slot,
        },
        Entry {
            name: "truncated",
            value: t_val,
            capture: t_slot,
        },
    ];
    let mut merger = JsonMerger::new(stamp.policy, record::Capture::default());
    merger.insert_entries(&entries);
    let (obj, _) = merger.finish();
    let header = Header {
        time: &time,
        level: "WARN",
        source: None,
        msg,
    };
    header.line(&obj)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "{ENABLE}: invalid log config: size={max_size_mb} backups={max_backups} age_days={max_age_days}"
    )]
    InvalidConfig {
        max_size_mb: u64,
        max_backups: u64,
        max_age_days: u64,
    },
    #[error("{ENABLE}: resolve log time zone")]
    Zone(#[from] ZoneError),
    #[error("{ENABLE}: prepare log dir {}", path.display())]
    PrepareDir {
        path: PathBuf,
        #[source]
        source: PermError,
    },
    #[error("{ENABLE}: prepare log file {}", path.display())]
    PrepareFile {
        path: PathBuf,
        #[source]
        source: PermError,
    },
    #[error("{ENABLE}: start log thread")]
    Spawn(#[source] io::Error),
    #[error("install global log subscriber")]
    Install(#[from] SetGlobalDefaultError),
}

pub struct Builder {
    config: Config,
    stdout: Box<dyn Write + Send>,
    clock: Arc<dyn Clock>,
    zone: Option<TimeZone>,
}

impl std::fmt::Debug for Builder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Builder")
            .field("config", &self.config)
            .field("clock", &self.clock)
            .field("zone", &self.zone)
            .finish_non_exhaustive()
    }
}

impl Builder {
    pub fn new(config: &Config) -> Self {
        Self {
            config: config.clone(),
            stdout: Box::new(io::stdout()),
            clock: Arc::new(SystemClock),
            zone: None,
        }
    }

    #[must_use]
    pub fn stdout(mut self, target: impl Write + Send + 'static) -> Self {
        self.stdout = Box::new(target);
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: impl Clock) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    #[must_use]
    pub fn time_zone(mut self, zone: TimeZone) -> Self {
        self.zone = Some(zone);
        self
    }

    pub fn install(self) -> Result<Guard, Error> {
        let (subscriber, guard) = self.build()?;
        let counters = guard
            .lanes
            .as_ref()
            .map(|lanes| Arc::clone(&lanes.counters));
        tracing::subscriber::set_global_default(subscriber).map_err(Error::Install)?;
        if let Some(counters) = counters {
            INSTALLED.get_or_init(|| counters);
        }
        Ok(guard)
    }

    pub fn build(self) -> Result<(Subscriber, Guard), Error> {
        let zone = match self.zone.as_ref() {
            Some(zone) => zone.clone(),
            None => zone::local_zone(env::var_os("TZ").as_deref())?,
        };
        let stamp = Stamp {
            clock: Arc::clone(&self.clock),
            zone,
            policy: self.config.policy,
        };
        let max = max_level(self.config.level);
        let Some(dir) = self.config.dir.clone() else {
            let layer = JsonLayer {
                max,
                stamp,
                lanes: Arc::new(Lanes::Console(Mutex::new(self.stdout))),
            };
            return Ok((Registry::default().with(layer), Guard { lanes: None }));
        };
        self.with_files(&dir, max, stamp)
    }

    fn with_files(
        self,
        dir: &Path,
        max: Level,
        stamp: Stamp,
    ) -> Result<(Subscriber, Guard), Error> {
        let limits = Limits::of(&self.config)?;
        let paths = Paths::of(dir, &self.config.file);
        paths.prepare()?;
        let lanes = FileLanes::start(self, &paths, limits, stamp.clone())?;
        let layer = JsonLayer {
            max,
            stamp,
            lanes: Arc::new(Lanes::Split {
                file: Arc::clone(&lanes.file),
                stdout: Arc::clone(&lanes.stdout),
            }),
        };
        paths.announce(&layer);
        lanes.trigger.fire();
        let guard = Guard { lanes: Some(lanes) };
        Ok((Registry::default().with(layer), guard))
    }
}

#[derive(Clone, Copy)]
struct Limits {
    bytes: u64,
    backups: u64,
    age_days: u64,
}

impl Limits {
    fn of(config: &Config) -> Result<Self, Error> {
        let positive = |value: u64| Some(value).filter(|value| *value > 0);
        let limits = positive(config.max_size_mb)
            .and_then(|size| size.checked_mul(MEGABYTE))
            .zip(positive(config.max_backups))
            .zip(positive(config.max_age_days));
        limits
            .map(|((bytes, backups), age_days)| Self {
                bytes,
                backups,
                age_days,
            })
            .ok_or(Error::InvalidConfig {
                max_size_mb: config.max_size_mb,
                max_backups: config.max_backups,
                max_age_days: config.max_age_days,
            })
    }
}

pub fn install(config: &Config) -> Result<Guard, Error> {
    Builder::new(config).install()
}

struct Paths {
    dir: PathBuf,
    file: PathBuf,
}

impl Paths {
    fn of(dir: &Path, file_name: &str) -> Self {
        let mut joined = dir.as_os_str().to_owned();
        joined.push("/");
        joined.push(file_name);
        Self {
            file: clean(Path::new(&joined)),
            dir: clean(dir),
        }
    }

    fn prepare(&self) -> Result<(), Error> {
        perm::ensure_dir(&self.dir).map_err(|source| Error::PrepareDir {
            path: self.dir.clone(),
            source,
        })?;
        perm::ensure_file(&self.file).map_err(|source| Error::PrepareFile {
            path: self.file.clone(),
            source,
        })
    }

    fn plan(&self, limits: Limits, compress: bool, clock: Arc<dyn Clock>) -> Plan {
        Plan {
            path: self.file.clone(),
            max_backups: limits.backups,
            max_age_days: limits.age_days,
            compress,
            clock,
        }
    }

    fn announce(&self, layer: &JsonLayer) {
        if !layer.emits(Level::INFO) {
            return;
        }
        let policy = layer.stamp.policy;
        let path_text = self.file.to_string_lossy();
        let archive_text = clean(&self.dir.join(ARCHIVE_DIR))
            .to_string_lossy()
            .into_owned();
        let (p_val, p_slot) = record::encode_text("path", &path_text, policy);
        let (a_val, a_slot) = record::encode_text("archive_dir", &archive_text, policy);
        let (b_val, b_slot) = record::encode_bool("async_stdout", true, policy);
        let entries = [
            Entry {
                name: "path",
                value: p_val,
                capture: p_slot,
            },
            Entry {
                name: "archive_dir",
                value: a_val,
                capture: a_slot,
            },
            Entry {
                name: "async_stdout",
                value: b_val,
                capture: b_slot,
            },
        ];
        let time = layer.stamp.text();
        let source = record::source_text(Some(file!()), Some(line!()));
        let header = Header {
            time: &time,
            level: record::level_text(Level::INFO),
            source: source.as_deref(),
            msg: STARTUP,
        };
        let mut merger = JsonMerger::new(policy, header.capture());
        merger.insert_entries(&entries);
        let (obj, capture) = merger.finish();
        layer.emit(&header, &obj, &capture);
    }
}

fn dir_of(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn clean(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir) => {}
                _ => parts.push(component),
            },
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return PathBuf::from(".");
    }
    parts.iter().collect()
}

const fn max_level(level: LogLevel) -> Level {
    match level {
        LogLevel::Debug => Level::DEBUG,
        LogLevel::Info => Level::INFO,
        LogLevel::Warn => Level::WARN,
        LogLevel::Error => Level::ERROR,
    }
}

#[derive(Debug)]
pub struct Guard {
    lanes: Option<FileLanes>,
}

impl Guard {
    #[cfg(all(test, not(shuttle)))]
    pub(crate) fn stats(&self) -> Stats {
        self.lanes
            .as_ref()
            .map_or_else(Stats::default, |lanes| lanes.counters.snapshot())
    }

    #[cfg(all(test, not(shuttle)))]
    pub(crate) fn path(&self) -> Option<&Path> {
        self.lanes.as_ref().map(|lanes| lanes.file.path())
    }

    #[cfg(all(test, not(shuttle)))]
    pub(crate) fn counters(&self) -> Option<Arc<Counters>> {
        self.lanes.as_ref().map(|lanes| Arc::clone(&lanes.counters))
    }
}

#[derive(Debug)]
struct FileLanes {
    stdout: Arc<StdoutLane>,
    stopped: Stopped,
    file: Arc<FileQueue>,
    trigger: Arc<Trigger>,
    maintenance: Option<JoinHandle<()>>,
    maintenance_stopped: Stopped,
    counters: Arc<Counters>,
    stamp: Stamp,
}

impl FileLanes {
    fn start(builder: Builder, paths: &Paths, limits: Limits, stamp: Stamp) -> Result<Self, Error> {
        let counters = Arc::new(Counters::default());
        let plan = paths.plan(limits, builder.config.compress, Arc::clone(&builder.clock));
        let worker = maintenance::spawn(plan).map_err(Error::Spawn)?;
        let file = Arc::new(
            FileQueue::start(FileLane::new(Settings {
                path: paths.file.clone(),
                max_bytes: limits.bytes,
                trigger: Arc::clone(&worker.trigger),
                counters: Arc::clone(&counters),
                clock: builder.clock,
            }))
            .map_err(Error::Spawn)?,
        );
        let (stdout, stopped) =
            StdoutLane::start(builder.stdout, Arc::clone(&counters), stamp.clone())
                .map_err(Error::Spawn)?;
        Ok(Self {
            stdout: Arc::new(stdout),
            stopped,
            file,
            trigger: worker.trigger,
            maintenance: Some(worker.handle),
            maintenance_stopped: worker.stopped,
            counters,
            stamp,
        })
    }
}

impl Drop for FileLanes {
    fn drop(&mut self) {
        self.stdout.close();
        if !self.stopped.wait(CLOSE_TIMEOUT) {
            self.stdout.abandon();
        }
        let stats = self.counters.snapshot();
        if stats.stdout_dropped != 0 || stats.stdout_truncated != 0 {
            let line = summary_line(
                &self.stamp,
                LANE_FAILED,
                stats.stdout_dropped,
                stats.stdout_truncated,
            );
            self.file.send(line);
        }
        self.file.close();
        let file_stats = self.counters.snapshot();
        if file_stats.file_dropped != 0 || file_stats.file_write_failed != 0 {
            eprintln!(
                "file log lane closed with losses: dropped={} write_failed={}",
                file_stats.file_dropped, file_stats.file_write_failed
            );
        }
        self.trigger.close();
        if let Some(handle) = self.maintenance.take()
            && self.maintenance_stopped.wait(CLOSE_TIMEOUT)
        {
            handle.join().ok();
        }
    }
}
