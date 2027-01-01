mod decode;
pub mod file;
mod model;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use envutil::Env;
use serde::Serialize;

pub use file::ProfileFileErrorCode;

use crate::{
    contract::{CONTRACT_VERSION, MAX_PROFILE_BYTES, PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV},
    digest::sha256_hex,
    error::Error,
};
pub use model::{
    AttemptTimeout, CapacityMode, DurationMode, ExecutorProfile, Identity, PositiveDuration,
    Profile, QueueCapacity, QueueMaxAge, QueueProfile, WorkerProfile,
};

const BOM: &[u8] = b"\xef\xbb\xbf";

impl From<PositiveDuration> for Duration {
    fn from(value: PositiveDuration) -> Self {
        value.0
    }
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
