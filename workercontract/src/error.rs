use crate::{
    contract::{PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV},
    profile::file::ProfileFileErrorCode,
};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("workercontract: {PROFILE_FILE_ENV} is required")]
    MissingProfileFile,
    #[error("workercontract: {PROFILE_FILE_ENV} must not contain surrounding whitespace")]
    PaddedProfileFile,
    #[error(
        "workercontract: {PROFILE_SOURCE_FILE_ENV} must be non-empty without surrounding whitespace"
    )]
    InvalidProfileSource,
    #[error("workercontract: worker profile: {}", .0.as_str())]
    ProfileFile(ProfileFileErrorCode),
    #[error("workercontract: worker profile: invalid file content")]
    ProfileContent,
    #[error("workercontract: worker profile: {0}")]
    Profile(String),
    #[error("workercontract: decode {worker} settings: {problem}")]
    Settings {
        worker: String,
        problem: SettingsProblem,
    },
    #[error(
        "workercontract: worker settings: decoder worker set must match profile; missing {0:?}"
    )]
    UndecodedSettings(Vec<String>),
    #[error("workercontract: worker registry: {worker}: {problem}")]
    Registration {
        worker: String,
        problem: RegistrationProblem,
    },
    #[error("workercontract: worker registry: profile must contain workers")]
    NoWorkers,
    #[error("workercontract: worker registry: got workers {registered:?}, want {profile:?}")]
    WorkerSet {
        registered: Vec<String>,
        profile: Vec<String>,
    },
    #[error("workercontract: encode diagnostics")]
    Encode(#[source] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsProblem {
    #[error("worker is missing")]
    Missing,
    #[error("worker was already decoded")]
    AlreadyDecoded,
    #[error("{0}")]
    Invalid(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RegistrationProblem {
    #[error("unknown worker")]
    UnknownWorker,
    #[error("duplicate worker")]
    DuplicateWorker,
    #[error("executor snapshot source required")]
    ExecutorSourceRequired,
    #[error("queue snapshot source required")]
    QueueSourceRequired,
    #[error("per-job deadline storage is not validated")]
    PerJobDeadlineUnvalidated,
}
