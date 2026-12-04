mod checker;
mod counters;
mod diagnostics;
mod exact;
mod metrics;
mod profile;
mod registry;
mod sampler;
mod settings;
mod shape;
#[cfg(test)]
mod tests;
mod tracker;

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::digest::{SHA256, digest};

pub use checker::{PROFILE_FILE_CHECK_INTERVAL, ProfileFileChecker, ProfileFileStatus};
pub use counters::{
    AdmissionResult, AdmissionTotals, AttemptOutcome, AttemptTotals, Counters, DiscardReason,
    DiscardTotals, WorkerTotals,
};
pub use diagnostics::{
    DiagnosticsEnvelope, ExecutorDiagnostics, ProfileDiagnostics, QueueDiagnostics,
    WorkerDiagnostics,
};
pub use metrics::{Labels, MetricFamily, MetricSample, MetricType, MetricValue, write_prometheus};
pub use profile::{
    CapacityMode, CapacityPolicy, DurationMode, DurationPolicy, ExecutorProfile, Identity,
    IdentitySummary, LoadedProfile, PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV, Profile,
    ProfileFileErrorCode, ProfileLookup, QueueProfile, WorkerProfile, load_profile_file,
    load_profile_from, load_profile_from_env,
};
pub use registry::{
    ExecutorSource, QueueBackend, QueueScope, QueueSource, Registration, Registry, RegistryBuilder,
    Totals, TotalsSource,
};
pub use sampler::{
    QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSampler, QueueSnapshot,
    QueueSnapshotErrorCode, QueueSnapshotStatus, QueueValues,
};
pub use settings::Settings;
pub use shape::{WorkerShape, shape_problems};
pub use tracker::{AttemptId, ExecutorSnapshot, ExecutorTracker};

pub const CONTRACT_VERSION: u32 = 1;
pub const MAX_PROFILE_BYTES: usize = 64 * 1024;
pub const MAX_CONFIGURED_WORKERS: usize = 4096;
pub const MAX_QUEUE_CAPACITY_ITEMS: usize = 1_048_576;
pub const MAX_FIXED_DURATION_MS: u64 = 86_400_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn epoch_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, millis)
}

fn millis(duration: Duration) -> u64 {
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
