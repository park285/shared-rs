use std::env;
use std::io::{self, Write};
use std::num::NonZeroU64;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use jiff::tz::TimeZone;
use tracing::Level;
use tracing::level_filters::LevelFilter;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::Registry;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;

use super::console::ConsoleLane;
use super::file::{FileLane, FileQueue};
use super::layer::{JsonLayer, Lane};
use super::maintenance::{self, Plan, Trigger};
use super::perm::{self, PermError};
use super::record::{self, Capture, Entry, Header, JsonMerger, encode_unsigned};
use super::state::{Clock, Stamp, SystemClock, Zone};
use super::stdout::{CLOSE_TIMEOUT, Queued, StdoutLane, Stopped};
use super::sync::atomic::{AtomicU64, Ordering};
use super::sync::thread::JoinHandle;
use super::zone::{self, ZoneError};
use super::{Policy, Subscriber};

pub const ARCHIVE_DIR: &str = "archive";
pub const COMPRESS_SUFFIX: &str = ".gz";
const MEGABYTE: u64 = 1024 * 1024;
const STARTUP: &str = "file_logging_enabled";
const LANE_FAILED: &str = "stdout lane write failed";
const ENABLE: &str = "logging: enable file logging with stdout";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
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

#[derive(Debug, Default)]
pub struct Counters {
    pub stdout_dropped: AtomicU64,
    pub stdout_truncated: AtomicU64,
    pub file_write_failed: AtomicU64,
    pub file_dropped: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> Stats {
        Stats {
            stdout_dropped: self.stdout_dropped.load(Ordering::Relaxed),
            stdout_truncated: self.stdout_truncated.load(Ordering::Relaxed),
            file_write_failed: self.file_write_failed.load(Ordering::Relaxed),
            file_dropped: self.file_dropped.load(Ordering::Relaxed),
        }
    }
}

pub fn stats() -> Stats {
    INSTALLED
        .get()
        .map_or_else(Stats::default, |counters| counters.snapshot())
}

pub fn summary_line(stamp: &Stamp, msg: &str, dropped: u64, truncated: u64) -> Bytes {
    let time = stamp.text();
    let (d_val, d_slot) = encode_unsigned("dropped", u128::from(dropped), stamp.policy);
    let (t_val, t_slot) = encode_unsigned("truncated", u128::from(truncated), stamp.policy);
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
    let mut merger = JsonMerger::new(stamp.policy, Capture::default());
    merger.insert_entries(entries);
    let (obj, _) = merger.finish();
    let header = Header {
        time: &time,
        level: "WARN",
        source: None,
        target: None,
        msg,
    };
    header.line(&obj)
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
        tracing::subscriber::set_global_default(subscriber)?;
        if let Some(lanes) = &guard.lanes {
            INSTALLED.get_or_init(|| Arc::clone(&lanes.counters));
        }
        Ok(guard)
    }

    pub fn build(self) -> Result<(Subscriber, Guard), Error> {
        let zone = match self.zone {
            Some(zone) => zone,
            None => zone::local_zone(env::var_os("TZ").as_deref())?,
        };
        let stamp = Stamp {
            clock: self.clock,
            zone: Zone::Local(zone),
            policy: self.config.policy,
        };
        let filter =
            Targets::new().with_default(LevelFilter::from_level(max_level(self.config.level)));
        let Some(dir) = self.config.dir.as_deref() else {
            let layer = JsonLayer {
                filter,
                stamp,
                shows_target: false,
                lane: Arc::new(ConsoleLane::new(self.stdout, false)),
            };
            return Ok((Registry::default().with(layer), Guard { lanes: None }));
        };
        let limits = Limits::of(&self.config)?;
        let paths = Paths::of(dir, &self.config.file);
        paths.prepare()?;
        let lanes = FileLanes::start(
            self.stdout,
            &paths,
            limits,
            self.config.compress,
            stamp.clone(),
        )
        .map_err(Error::Spawn)?;
        let layer = JsonLayer {
            filter,
            stamp,
            shows_target: false,
            lane: Arc::new(SplitLane {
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

#[derive(Debug)]
struct SplitLane {
    file: Arc<FileQueue>,
    stdout: Arc<StdoutLane>,
}

impl Lane for SplitLane {
    fn emit(&self, _level: Level, line: Bytes, capture: &Capture) {
        self.file.send(line.clone());
        self.stdout.send(Queued::bounded(line, capture));
    }
}

#[derive(Clone, Copy)]
struct Limits {
    bytes: u64,
    backups: NonZeroU64,
    age_days: NonZeroU64,
}

impl Limits {
    fn of(config: &Config) -> Result<Self, Error> {
        let limits = NonZeroU64::new(config.max_size_mb)
            .and_then(|size| size.get().checked_mul(MEGABYTE))
            .zip(NonZeroU64::new(config.max_backups))
            .zip(NonZeroU64::new(config.max_age_days));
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

    fn announce(&self, layer: &JsonLayer) {
        if !layer.filter.would_enable(module_path!(), &Level::INFO) {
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
            target: None,
            msg: STARTUP,
        };
        let mut merger = JsonMerger::new(policy, header.capture());
        merger.insert_entries(entries);
        let (obj, capture) = merger.finish();
        layer.lane.emit(Level::INFO, header.line(&obj), &capture);
    }
}

pub fn dir_of(path: &Path) -> &Path {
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
    fn start(
        stdout: Box<dyn Write + Send>,
        paths: &Paths,
        limits: Limits,
        compress: bool,
        stamp: Stamp,
    ) -> io::Result<Self> {
        let counters = Arc::new(Counters::default());
        let worker = maintenance::spawn(Plan {
            path: paths.file.clone(),
            max_backups: limits.backups,
            max_age_days: limits.age_days,
            compress,
            clock: Arc::clone(&stamp.clock),
        })?;
        let lane = FileLane::new(
            paths.file.clone(),
            limits.bytes,
            Arc::clone(&worker.trigger),
            Arc::clone(&counters),
            Arc::clone(&stamp.clock),
        );
        let file = Arc::new(FileQueue::start(lane)?);
        let (stdout, stopped) = StdoutLane::start(stdout, Arc::clone(&counters), stamp.clone())?;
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
