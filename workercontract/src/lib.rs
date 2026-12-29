mod checker;
mod counters;
mod diagnostics;
mod error;
mod metrics;
mod profile;
mod registry;
mod sampler;
mod settings;
mod shape;
#[cfg(test)]
mod tests;
mod tracker;

use std::ops::Add;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};

pub use checker::{ProfileFileChecker, ProfileFileStatus};
pub use counters::{
    AdmissionResult, AdmissionTotals, AttemptOutcome, AttemptTotals, Counters, DiscardReason,
    DiscardTotals, WorkerTotals,
};
pub use diagnostics::{
    DiagnosticsEnvelope, ExecutorDiagnostics, ProfileDiagnostics, QueueDiagnostics,
    WorkerDiagnostics,
};
pub use error::{Error, RegistrationProblem, SettingsProblem};
pub use metrics::{
    Labels, MetricFamily, MetricSample, MetricType, MetricValue, escape_help, escape_label_value,
    write_prometheus,
};
pub use profile::{
    AttemptTimeout, CapacityMode, DurationMode, ExecutorProfile, Identity, IdentitySummary,
    LoadedProfile, PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV, PositiveDuration, Profile,
    ProfileFileErrorCode, QueueCapacity, QueueMaxAge, QueueProfile, WorkerProfile,
    load_profile_file, load_profile_from, read_file,
};
pub use registry::{
    ExecutorSource, QueueBackend, QueueScope, QueueSource, QueueTarget, RUNTIME, Registration,
    Registry, RegistryBuilder, Totals, TotalsSource,
};
#[cfg(feature = "tokio")]
pub use sampler::QueueSampler;
pub use sampler::{
    QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSnapshot, QueueSnapshotErrorCode,
    QueueSnapshotStatus, QueueValues,
};
pub use settings::Settings;
pub use shape::{WorkerShape, shape_problems};
pub use tracker::{AttemptGuard, ExecutorSnapshot, ExecutorTracker, WorkerGuard};

pub const CONTRACT_VERSION: u32 = 1;
pub(crate) const MAX_PROFILE_BYTES: usize = 64 * 1024;
pub const MAX_CONFIGURED_WORKERS: usize = 4096;
pub const MAX_QUEUE_CAPACITY_ITEMS: usize = 1_048_576;
pub const MAX_FIXED_DURATION_MS: u64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleTime {
    pub wall: SystemTime,
    pub mono: Instant,
}

impl SampleTime {
    pub const fn new(wall: SystemTime, mono: Instant) -> Self {
        Self { wall, mono }
    }

    pub fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            mono: Instant::now(),
        }
    }

    pub fn checked_sub(self, rhs: Duration) -> Option<Self> {
        Some(Self {
            wall: self.wall.checked_sub(rhs)?,
            mono: self.mono.checked_sub(rhs)?,
        })
    }
}

impl Add<Duration> for SampleTime {
    type Output = Self;

    fn add(self, rhs: Duration) -> Self::Output {
        Self {
            wall: self.wall + rhs,
            mono: self.mono + rhs,
        }
    }
}

pub(crate) fn unix_milli(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(error) => {
            let duration = error.duration();
            let millis = duration.as_millis();
            let floored = if duration.subsec_nanos() % 1_000_000 == 0 {
                millis
            } else {
                millis.saturating_add(1)
            };
            i64::try_from(floored).map_or(i64::MIN, |value| -value)
        }
    }
}

pub(crate) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digest = digest(&SHA256, bytes);
    let mut text = String::with_capacity(digest.as_ref().len() * 2);
    for byte in digest.as_ref() {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}
