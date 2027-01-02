#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
#[cfg(feature = "tokio")]
use std::time::Duration;
use std::time::SystemTime;

#[cfg(feature = "tokio")]
use tokio::time::{Instant, MissedTickBehavior, interval_at};

use crate::profile::{LoadedProfile, ProfileFileErrorCode};
use crate::{digest::sha256_hex, profile, time::unix_milli};

#[cfg(feature = "tokio")]
pub const PROFILE_FILE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

fn observe(path: &Path, loaded_hash: &str) -> Option<ProfileFileErrorCode> {
    match profile::read_file(path) {
        Err(code) => Some(code),
        Ok(raw) if sha256_hex(&raw) == loaded_hash => None,
        Ok(_) => Some(ProfileFileErrorCode::Changed),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileFileStatus {
    pub matches: bool,
    pub checked_at_epoch_ms: i64,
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
                checked_at_epoch_ms: unix_milli(loaded_at),
                error_code: None,
            }),
        };
        if loaded.observes_source() {
            checker.check(loaded_at);
        }
        checker
    }

    pub fn check(&self, now: SystemTime) -> ProfileFileStatus {
        self.record(observe(&self.path, &self.loaded_hash), now)
    }

    fn record(
        &self,
        error_code: Option<ProfileFileErrorCode>,
        now: SystemTime,
    ) -> ProfileFileStatus {
        let status = ProfileFileStatus {
            matches: error_code.is_none(),
            checked_at_epoch_ms: unix_milli(now),
            error_code,
        };
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
        status
    }

    pub fn status(&self) -> ProfileFileStatus {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(feature = "tokio")]
    pub async fn run(&self) {
        let mut ticks = interval_at(
            Instant::now() + PROFILE_FILE_CHECK_INTERVAL,
            PROFILE_FILE_CHECK_INTERVAL,
        );
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            let now = SystemTime::now();
            let (path, loaded_hash) = (self.path.clone(), self.loaded_hash.clone());
            let error_code =
                match tokio::task::spawn_blocking(move || observe(&path, &loaded_hash)).await {
                    Ok(error_code) => error_code,
                    Err(error) => match error.try_into_panic() {
                        Ok(payload) => std::panic::resume_unwind(payload),
                        Err(_) => return,
                    },
                };
            self.record(error_code, now);
        }
    }
}
