use std::{error, fmt};

use crate::profile::{PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV, ProfileFileErrorCode};

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    MissingProfileFile,
    PaddedProfileFile,
    InvalidProfileSource,
    ProfileFile(ProfileFileErrorCode),
    ProfileContent,
    Profile(String),
    Settings {
        worker: String,
        problem: SettingsProblem,
    },
    UndecodedSettings(Vec<String>),
    Registration {
        worker: String,
        problem: RegistrationProblem,
    },
    NoWorkers,
    WorkerSet {
        registered: Vec<String>,
        profile: Vec<String>,
    },
    Encode(serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettingsProblem {
    Missing,
    AlreadyDecoded,
    Invalid(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegistrationProblem {
    UnknownWorker,
    DuplicateWorker,
    ExecutorSourceRequired,
    QueueSourceRequired,
    PerJobDeadlineUnvalidated,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("workercontract: ")?;
        match self {
            Self::MissingProfileFile => write!(formatter, "{PROFILE_FILE_ENV} is required"),
            Self::PaddedProfileFile => write!(
                formatter,
                "{PROFILE_FILE_ENV} must not contain surrounding whitespace"
            ),
            Self::InvalidProfileSource => write!(
                formatter,
                "{PROFILE_SOURCE_FILE_ENV} must be non-empty without surrounding whitespace"
            ),
            Self::ProfileFile(code) => write!(formatter, "worker profile: {}", code.as_str()),
            Self::ProfileContent => formatter.write_str("worker profile: invalid file content"),
            Self::Profile(problem) => write!(formatter, "worker profile: {problem}"),
            Self::Settings { worker, problem } => {
                write!(formatter, "decode {worker} settings: {problem}")
            }
            Self::UndecodedSettings(missing) => write!(
                formatter,
                "worker settings: decoder worker set must match profile; missing {missing:?}"
            ),
            Self::Registration { worker, problem } => {
                write!(formatter, "worker registry: {worker}: {problem}")
            }
            Self::NoWorkers => formatter.write_str("worker registry: profile must contain workers"),
            Self::WorkerSet {
                registered,
                profile,
            } => write!(
                formatter,
                "worker registry: got workers {registered:?}, want {profile:?}"
            ),
            Self::Encode(source) => write!(formatter, "encode diagnostics: {source}"),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Encode(source) => Some(source),
            _ => None,
        }
    }
}

impl fmt::Display for SettingsProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str("worker is missing"),
            Self::AlreadyDecoded => formatter.write_str("worker was already decoded"),
            Self::Invalid(problem) => formatter.write_str(problem),
        }
    }
}

impl fmt::Display for RegistrationProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownWorker => "unknown worker",
            Self::DuplicateWorker => "duplicate worker",
            Self::ExecutorSourceRequired => "executor snapshot source required",
            Self::QueueSourceRequired => "queue snapshot source required",
            Self::PerJobDeadlineUnvalidated => "per-job deadline storage is not validated",
        })
    }
}
