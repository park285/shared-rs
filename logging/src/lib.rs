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
#[cfg(test)]
mod tests;
mod zone;

use std::env;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::SystemTime;

use time::UtcOffset;
use tracing::Level;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::Registry;
use tracing_subscriber::layer::{Layered, SubscriberExt};

use file::{FileLane, FileQueue, Settings};
use layer::Lanes;
use maintenance::{Plan, Trigger};
use record::{Fields, Header};
use state::{Counters, Stamp};
use stdout::{CLOSE_TIMEOUT, StdoutLane, Stopped};

pub use layer::JsonLayer;
pub use perm::PermError;
pub use redact::redact_diagnostic;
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
}

pub fn stats() -> Stats {
    INSTALLED
        .get()
        .map_or_else(Stats::default, |counters| counters.snapshot())
}

fn summary_line(stamp: &Stamp, msg: &str, dropped: u64, truncated: u64) -> Vec<u8> {
    let time = stamp.text();
    let mut fields = Fields::new(stamp.policy);
    fields.number("dropped", &dropped);
    fields.number("truncated", &truncated);
    let header = Header {
        time: &time,
        level: "WARN",
        source: None,
        msg,
    };
    header.line(&[&fields])
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub enum Error {
    InvalidConfig {
        max_size_mb: u64,
        max_backups: u64,
        max_age_days: u64,
    },
    Zone(ZoneError),
    PrepareDir {
        path: PathBuf,
        source: PermError,
    },
    PrepareFile {
        path: PathBuf,
        source: PermError,
    },
    Spawn(io::Error),
    Install(SetGlobalDefaultError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig {
                max_size_mb,
                max_backups,
                max_age_days,
            } => write!(
                f,
                "{ENABLE}: invalid log config: size={max_size_mb} backups={max_backups} age_days={max_age_days}"
            ),
            Self::Zone(error) => write!(f, "{ENABLE}: resolve log time zone: {error}"),
            Self::PrepareDir { path, source } => write!(
                f,
                "{ENABLE}: prepare log dir failed: {}",
                source.describe(path)
            ),
            Self::PrepareFile { path, source } => write!(
                f,
                "{ENABLE}: prepare log file failed: {}",
                source.describe(path)
            ),
            Self::Spawn(error) => write!(f, "{ENABLE}: start log thread: {error}"),
            Self::Install(error) => write!(f, "install global log subscriber: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidConfig { .. } => None,
            Self::Zone(error) => Some(error),
            Self::PrepareDir { source, .. } | Self::PrepareFile { source, .. } => Some(source),
            Self::Spawn(error) => Some(error),
            Self::Install(error) => Some(error),
        }
    }
}

pub struct Builder {
    config: Config,
    stdout: Box<dyn Write + Send>,
    clock: fn() -> SystemTime,
    offset: Option<UtcOffset>,
}

impl std::fmt::Debug for Builder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Builder")
            .field("config", &self.config)
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Builder {
    pub fn new(config: &Config) -> Self {
        Self {
            config: config.clone(),
            stdout: Box::new(io::stdout()),
            clock: SystemTime::now,
            offset: None,
        }
    }

    #[must_use]
    pub fn stdout(mut self, target: impl Write + Send + 'static) -> Self {
        self.stdout = Box::new(target);
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub const fn offset(mut self, offset: UtcOffset) -> Self {
        self.offset = Some(offset);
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
        let offset = match self.offset {
            Some(offset) => offset,
            None => zone::local_offset(env::var_os("TZ")).map_err(Error::Zone)?,
        };
        let stamp = Stamp {
            clock: self.clock,
            offset,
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
        let lanes = FileLanes::start(self, &paths, limits, stamp)?;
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

    fn plan(&self, limits: Limits, compress: bool, clock: fn() -> SystemTime) -> Plan {
        Plan {
            path: self.file.clone(),
            max_backups: limits.backups,
            max_age_days: limits.age_days,
            compress,
            clock,
        }
    }

    fn announce(&self, layer: &JsonLayer) {
        let mut fields = Fields::new(layer.stamp.policy);
        fields.text("path", &self.file.to_string_lossy());
        fields.text(
            "archive_dir",
            &clean(&self.dir.join(ARCHIVE_DIR)).to_string_lossy(),
        );
        fields.number("async_stdout", &true);
        if !layer.emits(Level::INFO) {
            return;
        }
        let time = layer.stamp.text();
        let source = record::source_text(Some(file!()), Some(line!()));
        let header = Header {
            time: &time,
            level: record::level_text(Level::INFO),
            source: source.as_deref(),
            msg: STARTUP,
        };
        layer.emit(&header, &[&fields]);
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
    #[cfg(test)]
    pub(crate) fn stats(&self) -> Stats {
        self.lanes
            .as_ref()
            .map_or_else(Stats::default, |lanes| lanes.counters.snapshot())
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> Option<&Path> {
        self.lanes.as_ref().map(|lanes| lanes.file.path())
    }
}

#[derive(Debug)]
struct FileLanes {
    stdout: Arc<StdoutLane>,
    stopped: Stopped,
    file: Arc<FileQueue>,
    trigger: Arc<Trigger>,
    maintenance: Option<JoinHandle<()>>,
    counters: Arc<Counters>,
    stamp: Stamp,
}

impl FileLanes {
    fn start(builder: Builder, paths: &Paths, limits: Limits, stamp: Stamp) -> Result<Self, Error> {
        let counters = Arc::new(Counters::default());
        let plan = paths.plan(limits, builder.config.compress, builder.clock);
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
        let (stdout, stopped) = StdoutLane::start(builder.stdout, Arc::clone(&counters), stamp)
            .map_err(Error::Spawn)?;
        Ok(Self {
            stdout: Arc::new(stdout),
            stopped,
            file,
            trigger: worker.trigger,
            maintenance: Some(worker.handle),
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
        self.trigger.close();
        if let Some(handle) = self.maintenance.take() {
            handle.join().ok();
        }
    }
}
