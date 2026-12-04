#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::time::{Instant, MissedTickBehavior, interval_at};

use crate::profile::{LoadedProfile, ProfileFileErrorCode};
use crate::{epoch_ms, profile, sha256_hex};

pub const PROFILE_FILE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileFileStatus {
    pub matches: bool,
    pub checked_at_epoch_ms: u64,
    pub error_code: Option<ProfileFileErrorCode>,
}

#[derive(Debug)]
pub struct ProfileFileChecker {
    path: PathBuf,
    loaded_hash: String,
    status: Mutex<ProfileFileStatus>,
}

impl ProfileFileChecker {
    pub fn new(loaded: &LoadedProfile, loaded_at: SystemTime) -> Self {
        let checker = Self {
            path: loaded.observed_path().to_owned(),
            loaded_hash: loaded.hash().to_owned(),
            status: Mutex::new(ProfileFileStatus {
                matches: true,
                checked_at_epoch_ms: epoch_ms(loaded_at),
                error_code: None,
            }),
        };
        if loaded.observes_source() {
            checker.check(loaded_at);
        }
        checker
    }

    pub fn check(&self, now: SystemTime) -> ProfileFileStatus {
        let error_code = match profile::read_file(&self.path) {
            Err(code) => Some(code),
            Ok(raw) if sha256_hex(&raw) == self.loaded_hash => None,
            Ok(_) => Some(ProfileFileErrorCode::Changed),
        };
        let status = ProfileFileStatus {
            matches: error_code.is_none(),
            checked_at_epoch_ms: epoch_ms(now),
            error_code,
        };
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
        status
    }

    pub fn status(&self) -> ProfileFileStatus {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn run(&self) {
        let mut ticks = interval_at(
            Instant::now() + PROFILE_FILE_CHECK_INTERVAL,
            PROFILE_FILE_CHECK_INTERVAL,
        );
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            self.check(SystemTime::now());
        }
    }
}
