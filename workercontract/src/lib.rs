mod checker;
mod contract;
mod counters;
mod diagnostics;
mod digest;
mod error;
mod metrics;
mod profile;
mod registry;
mod sampler;
mod settings;
mod shape;
#[cfg(test)]
mod tests;
mod time;
mod tracker;

pub use checker::{ProfileFileChecker, ProfileFileStatus};
pub use contract::{
    CONTRACT_VERSION, MAX_CONFIGURED_WORKERS, MAX_FIXED_DURATION_MS, MAX_QUEUE_CAPACITY_ITEMS,
    PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV,
};
pub use counters::{
    AdmissionResult, AdmissionTotals, AttemptOutcome, AttemptTotals, Counters, DiscardReason,
    DiscardTotals, WorkerTotals,
};
pub use diagnostics::{
    DiagnosticsEnvelope, ExecutorDiagnostics, ProfileDiagnostics, QueueBackend, QueueDiagnostics,
    QueueScope, QueueTarget, WorkerDiagnostics,
};
pub use error::{Error, RegistrationProblem, SettingsProblem};
pub use metrics::{
    Labels, MetricFamily, MetricSample, MetricType, MetricValue, escape_help, escape_label_value,
    write_prometheus,
};
pub use profile::{
    AttemptTimeout, CapacityMode, DurationMode, ExecutorProfile, Identity, IdentitySummary,
    LoadedProfile, PositiveDuration, Profile, ProfileFileErrorCode, QueueCapacity, QueueMaxAge,
    QueueProfile, WorkerProfile, load_profile_file, load_profile_from, read_file,
};
pub use registry::{
    ExecutorSource, QueueSource, RUNTIME, Registration, Registry, RegistryBuilder, Totals,
    TotalsSource,
};
#[cfg(feature = "tokio")]
pub use sampler::QueueSampler;
pub use sampler::{
    QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSnapshot, QueueSnapshotErrorCode,
    QueueSnapshotStatus, QueueValues,
};
pub use settings::Settings;
pub use shape::{WorkerShape, shape_problems};
pub use time::SampleTime;
pub use tracker::{AttemptGuard, ExecutorSnapshot, ExecutorTracker, WorkerGuard};
