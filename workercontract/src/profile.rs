mod decode;
mod file;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::time::Duration;

use envutil::Env;
use jsonv::RawJson;
use serde::Serialize;

pub use file::ProfileFileErrorCode;

use crate::{CONTRACT_VERSION, Error, MAX_PROFILE_BYTES, sha256_hex};

pub const PROFILE_FILE_ENV: &str = "STACK_WORKER_PROFILE_FILE";
pub const PROFILE_SOURCE_FILE_ENV: &str = "STACK_WORKER_PROFILE_SOURCE_FILE";

const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub service: &'a str,
    pub role: &'a str,
    pub worker_ids: &'a [&'a str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("duration must be greater than zero")]
pub struct ZeroDurationError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PositiveDuration(Duration);

impl PositiveDuration {
    pub const fn new(duration: Duration) -> Option<Self> {
        if duration.is_zero() {
            None
        } else {
            Some(Self(duration))
        }
    }

    pub const fn from_millis(ms: u64) -> Option<Self> {
        if ms == 0 {
            None
        } else {
            Some(Self(Duration::from_millis(ms)))
        }
    }

    pub const fn from_nonzero_millis(ms: NonZeroU64) -> Self {
        Self(Duration::from_millis(ms.get()))
    }

    pub const fn as_duration(self) -> Duration {
        self.0
    }

    pub fn as_millis(self) -> u64 {
        crate::millis(self.0)
    }
}

impl From<PositiveDuration> for Duration {
    fn from(value: PositiveDuration) -> Self {
        value.0
    }
}

impl TryFrom<Duration> for PositiveDuration {
    type Error = ZeroDurationError;

    fn try_from(value: Duration) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(ZeroDurationError)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurationMode {
    Fixed,
    PerJob,
    None,
}

impl DurationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::PerJob => "per_job",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptTimeout {
    Fixed(PositiveDuration),
    PerJob,
}

impl AttemptTimeout {
    pub const fn mode(self) -> DurationMode {
        match self {
            Self::Fixed(_) => DurationMode::Fixed,
            Self::PerJob => DurationMode::PerJob,
        }
    }

    pub const fn fixed(self) -> Option<PositiveDuration> {
        match self {
            Self::Fixed(duration) => Some(duration),
            Self::PerJob => None,
        }
    }

    pub const fn fixed_duration(self) -> Option<Duration> {
        match self {
            Self::Fixed(duration) => Some(duration.as_duration()),
            Self::PerJob => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMaxAge {
    Fixed(PositiveDuration),
    PerJob,
    None,
}

impl QueueMaxAge {
    pub const fn mode(self) -> DurationMode {
        match self {
            Self::Fixed(_) => DurationMode::Fixed,
            Self::PerJob => DurationMode::PerJob,
            Self::None => DurationMode::None,
        }
    }

    pub const fn fixed(self) -> Option<PositiveDuration> {
        match self {
            Self::Fixed(duration) => Some(duration),
            Self::PerJob | Self::None => None,
        }
    }

    pub const fn fixed_duration(self) -> Option<Duration> {
        match self {
            Self::Fixed(duration) => Some(duration.as_duration()),
            Self::PerJob | Self::None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapacityMode {
    Bounded,
    Unbounded,
}

impl CapacityMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bounded => "bounded",
            Self::Unbounded => "unbounded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueCapacity {
    Bounded(NonZeroUsize),
    Unbounded,
}

impl QueueCapacity {
    pub const fn mode(self) -> CapacityMode {
        match self {
            Self::Bounded(_) => CapacityMode::Bounded,
            Self::Unbounded => CapacityMode::Unbounded,
        }
    }

    pub const fn bound(self) -> Option<NonZeroUsize> {
        match self {
            Self::Bounded(items) => Some(items),
            Self::Unbounded => None,
        }
    }

    pub const fn items(self) -> Option<usize> {
        match self {
            Self::Bounded(items) => Some(items.get()),
            Self::Unbounded => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutorProfile {
    pub enabled: bool,
    pub configured_workers: usize,
    pub attempt_timeout: AttemptTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueProfile {
    pub capacity: QueueCapacity,
    pub max_age: QueueMaxAge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerProfile {
    pub executor: ExecutorProfile,
    pub queue: QueueProfile,
    settings: RawJson,
}

impl WorkerProfile {
    pub const fn raw_settings(&self) -> &RawJson {
        &self.settings
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub service: String,
    pub role: String,
    pub profile_id: String,
    pub workers: BTreeMap<String, WorkerProfile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedProfile {
    profile: Profile,
    hash: String,
    path: PathBuf,
    source: Option<PathBuf>,
}

impl LoadedProfile {
    pub fn from_bytes(
        raw: &[u8],
        path: impl Into<PathBuf>,
        identity: Identity<'_>,
    ) -> Result<Self, Error> {
        if raw.is_empty() || raw.len() > MAX_PROFILE_BYTES || raw.starts_with(BOM) {
            return Err(Error::ProfileContent);
        }
        Ok(Self {
            profile: decode::profile(raw, identity).map_err(Error::Profile)?,
            hash: sha256_hex(raw),
            path: path.into(),
            source: None,
        })
    }

    pub const fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn identity_summary(&self) -> IdentitySummary {
        IdentitySummary {
            contract_version: CONTRACT_VERSION,
            service: self.profile.service.clone(),
            role: self.profile.role.clone(),
            profile_id: self.profile.profile_id.clone(),
            profile_hash: self.hash.clone(),
            workers: self.profile.workers.keys().cloned().collect(),
        }
    }

    pub(crate) fn observed_path(&self) -> &Path {
        self.source.as_deref().unwrap_or(&self.path)
    }

    pub(crate) const fn observes_source(&self) -> bool {
        self.source.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySummary {
    pub contract_version: u32,
    pub service: String,
    pub role: String,
    pub profile_id: String,
    pub profile_hash: String,
    pub workers: Vec<String>,
}

pub fn load_profile_file(
    path: impl AsRef<Path>,
    identity: Identity<'_>,
) -> Result<LoadedProfile, Error> {
    let path = path.as_ref();
    let raw = file::read(path).map_err(Error::ProfileFile)?;
    LoadedProfile::from_bytes(&raw, path, identity)
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, ProfileFileErrorCode> {
    file::read(path)
}

pub fn load_profile_from(identity: Identity<'_>, env: &Env) -> Result<LoadedProfile, Error> {
    let path = env
        .var_os(PROFILE_FILE_ENV)
        .filter(|path| !path.is_empty())
        .ok_or(Error::MissingProfileFile)?;
    if padded(path) {
        return Err(Error::PaddedProfileFile);
    }
    let source = env.var_os(PROFILE_SOURCE_FILE_ENV);
    if source.is_some_and(|source| source.is_empty() || padded(source)) {
        return Err(Error::InvalidProfileSource);
    }
    let mut loaded = load_profile_file(PathBuf::from(path), identity)?;
    loaded.source = source.map(PathBuf::from);
    Ok(loaded)
}

fn padded(value: &OsStr) -> bool {
    let text = value.to_string_lossy();
    text.trim() != text
}
