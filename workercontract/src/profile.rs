mod decode;
mod file;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

pub use file::ProfileFileErrorCode;

use crate::{CONTRACT_VERSION, Error, MAX_PROFILE_BYTES, sha256_hex};

pub const PROFILE_FILE_ENV: &str = "STACK_WORKER_PROFILE_FILE";
pub const PROFILE_SOURCE_FILE_ENV: &str = "STACK_WORKER_PROFILE_SOURCE_FILE";

const BOM: &[u8] = b"\xef\xbb\xbf";

pub type ProfileLookup<'a> = dyn Fn(&str) -> Option<OsString> + 'a;

#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub service: &'a str,
    pub role: &'a str,
    pub worker_ids: &'a [&'a str],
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
pub enum DurationPolicy {
    Fixed(Duration),
    PerJob,
    None,
}

impl DurationPolicy {
    pub const fn mode(self) -> DurationMode {
        match self {
            Self::Fixed(_) => DurationMode::Fixed,
            Self::PerJob => DurationMode::PerJob,
            Self::None => DurationMode::None,
        }
    }

    pub const fn fixed(self) -> Option<Duration> {
        if let Self::Fixed(duration) = self {
            Some(duration)
        } else {
            None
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
pub enum CapacityPolicy {
    Bounded(usize),
    Unbounded,
}

impl CapacityPolicy {
    pub const fn mode(self) -> CapacityMode {
        match self {
            Self::Bounded(_) => CapacityMode::Bounded,
            Self::Unbounded => CapacityMode::Unbounded,
        }
    }

    pub const fn items(self) -> Option<usize> {
        if let Self::Bounded(items) = self {
            Some(items)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutorProfile {
    pub enabled: bool,
    pub configured_workers: usize,
    pub attempt_timeout: DurationPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueProfile {
    pub capacity: CapacityPolicy,
    pub max_age: DurationPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerProfile {
    pub executor: ExecutorProfile,
    pub queue: QueueProfile,
    settings: serde_json::Value,
}

impl WorkerProfile {
    pub(crate) const fn settings(&self) -> &serde_json::Value {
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
    let raw = file::read(path)
        .map_err(|code| Error::new(format!("workercontract: worker profile: {}", code.as_str())))?;
    if raw.is_empty() || raw.len() > MAX_PROFILE_BYTES || raw.starts_with(BOM) {
        return Err(Error::new(
            "workercontract: worker profile: invalid file content",
        ));
    }
    let profile = decode::profile(&raw, identity)
        .map_err(|message| Error::new(format!("workercontract: worker profile: {message}")))?;
    Ok(LoadedProfile {
        profile,
        hash: sha256_hex(&raw),
        path: path.to_owned(),
        source: None,
    })
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, ProfileFileErrorCode> {
    file::read(path)
}

pub fn load_profile_from_env(identity: Identity<'_>) -> Result<LoadedProfile, Error> {
    load_profile_from(identity, &|name| std::env::var_os(name))
}

pub fn load_profile_from(
    identity: Identity<'_>,
    lookup: &ProfileLookup<'_>,
) -> Result<LoadedProfile, Error> {
    let path = lookup(PROFILE_FILE_ENV)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| Error::new(format!("workercontract: {PROFILE_FILE_ENV} is required")))?;
    if padded(&path) {
        return Err(Error::new(format!(
            "workercontract: {PROFILE_FILE_ENV} must not contain surrounding whitespace"
        )));
    }
    let source = lookup(PROFILE_SOURCE_FILE_ENV);
    if source
        .as_deref()
        .is_some_and(|source| source.is_empty() || padded(source))
    {
        return Err(Error::new(format!(
            "workercontract: {PROFILE_SOURCE_FILE_ENV} must be non-empty without surrounding whitespace"
        )));
    }
    let mut loaded = load_profile_file(PathBuf::from(path), identity)?;
    loaded.source = source.map(PathBuf::from);
    Ok(loaded)
}

fn padded(value: &OsStr) -> bool {
    let text = value.to_string_lossy();
    text.trim() != text
}
