#[cfg(test)]
pub mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

#[cfg(feature = "http")]
use bytes::Bytes;
#[cfg(feature = "http")]
use http::{
    Response, StatusCode,
    header::{CONTENT_TYPE, HeaderValue},
};

use crate::checker::{ProfileFileChecker, ProfileFileStatus};
use crate::counters::{Counters, WorkerTotals};
use crate::diagnostics::{
    DiagnosticsEnvelope, ExecutorDiagnostics, QueueDiagnostics, WorkerDiagnostics,
};
pub use crate::diagnostics::{QueueBackend, QueueScope};
use crate::profile::{DurationMode, LoadedProfile, WorkerProfile};
use crate::sampler::{QueueSnapshot, QueueValues};
use crate::tracker::ExecutorSnapshot;
use crate::{Error, RegistrationProblem, SampleTime};

pub const RUNTIME: &str = "rust";

pub type ExecutorSource = Box<dyn Fn() -> Option<ExecutorSnapshot> + Send + Sync>;
pub type QueueSource = Box<dyn Fn() -> QueueSnapshot + Send + Sync>;
pub type TotalsSource = Box<dyn Fn() -> WorkerTotals + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueTarget {
    Memory,
    Sqlite(QueueScope),
    Postgres(QueueScope),
    Valkey(QueueScope),
}

impl QueueTarget {
    pub const fn backend(self) -> QueueBackend {
        match self {
            Self::Memory => QueueBackend::Memory,
            Self::Sqlite(_) => QueueBackend::Sqlite,
            Self::Postgres(_) => QueueBackend::Postgres,
            Self::Valkey(_) => QueueBackend::Valkey,
        }
    }

    pub const fn scope(self) -> QueueScope {
        match self {
            Self::Memory => QueueScope::Process,
            Self::Sqlite(scope) | Self::Postgres(scope) | Self::Valkey(scope) => scope,
        }
    }
}

pub enum Totals {
    Counters(Arc<Counters>),
    Snapshot(TotalsSource),
}

impl fmt::Debug for Totals {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Counters(counters) => formatter.debug_tuple("Counters").field(counters).finish(),
            Self::Snapshot(_) => formatter.debug_tuple("Snapshot").finish_non_exhaustive(),
        }
    }
}

impl Totals {
    fn snapshot(&self) -> WorkerTotals {
        match self {
            Self::Counters(counters) => counters.snapshot(),
            Self::Snapshot(source) => source(),
        }
    }
}

pub struct Registration {
    pub worker_id: String,
    pub queue_target: QueueTarget,
    pub per_job_deadline_validated: bool,
    pub executor: Option<ExecutorSource>,
    pub queue: Option<QueueSource>,
    pub totals: Totals,
}

impl fmt::Debug for Registration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Registration")
            .field("worker_id", &self.worker_id)
            .field("queue_target", &self.queue_target)
            .field(
                "per_job_deadline_validated",
                &self.per_job_deadline_validated,
            )
            .field("executor", &self.executor.is_some())
            .field("queue", &self.queue.is_some())
            .field("totals", &self.totals)
            .finish()
    }
}

#[derive(Debug)]
pub struct RegistryBuilder {
    loaded: LoadedProfile,
    checker: Arc<ProfileFileChecker>,
    registrations: BTreeMap<String, Registration>,
}

impl RegistryBuilder {
    pub const fn new(loaded: LoadedProfile, checker: Arc<ProfileFileChecker>) -> Self {
        Self {
            loaded,
            checker,
            registrations: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, registration: Registration) -> Result<(), Error> {
        let id = registration.worker_id.as_str();
        let failure = |problem| Error::Registration {
            worker: id.to_owned(),
            problem,
        };
        let worker = self
            .loaded
            .profile()
            .workers
            .get(id)
            .ok_or_else(|| failure(RegistrationProblem::UnknownWorker))?;
        if self.registrations.contains_key(id) {
            return Err(failure(RegistrationProblem::DuplicateWorker));
        }
        if let Some(problem) = registration_problem(worker, &registration) {
            return Err(failure(problem));
        }
        self.registrations
            .insert(registration.worker_id.clone(), registration);
        Ok(())
    }

    pub fn seal(self) -> Result<Registry, Error> {
        let profile = &self.loaded.profile().workers;
        if profile.is_empty() {
            return Err(Error::NoWorkers);
        }
        if !self.registrations.keys().eq(profile.keys()) {
            return Err(Error::WorkerSet {
                registered: self.registrations.keys().cloned().collect(),
                profile: profile.keys().cloned().collect(),
            });
        }
        Ok(Registry {
            loaded: self.loaded,
            checker: self.checker,
            registrations: self.registrations,
        })
    }
}

fn registration_problem(
    worker: &WorkerProfile,
    registration: &Registration,
) -> Option<RegistrationProblem> {
    let enabled = worker.executor.enabled;
    if enabled && registration.executor.is_none() {
        Some(RegistrationProblem::ExecutorSourceRequired)
    } else if registration.queue.is_none()
        && (registration.queue_target != QueueTarget::Memory || enabled)
    {
        Some(RegistrationProblem::QueueSourceRequired)
    } else if worker.executor.attempt_timeout.mode() == DurationMode::PerJob
        && !registration.per_job_deadline_validated
    {
        Some(RegistrationProblem::PerJobDeadlineUnvalidated)
    } else {
        None
    }
}

#[derive(Debug)]
pub struct Registry {
    loaded: LoadedProfile,
    checker: Arc<ProfileFileChecker>,
    registrations: BTreeMap<String, Registration>,
}

impl Registry {
    pub fn diagnostics(&self, observed_at: SampleTime) -> DiagnosticsEnvelope {
        let workers = self
            .workers()
            .map(|(id, worker, registration)| {
                (
                    id.to_owned(),
                    worker_diagnostics(worker, registration, observed_at),
                )
            })
            .collect();
        DiagnosticsEnvelope::new(
            &self.loaded,
            self.checker.status(),
            observed_at.wall,
            workers,
        )
    }

    #[cfg(feature = "http")]
    pub fn response(&self, observed_at: SampleTime) -> Result<Response<Bytes>, Error> {
        let envelope = self.diagnostics(observed_at);
        let body = serde_json::to_vec(&envelope).map_err(Error::Encode)?;
        let mut response = Response::new(Bytes::from(body));
        if !envelope.complete {
            *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        }
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(response)
    }

    pub(crate) const fn loaded(&self) -> &LoadedProfile {
        &self.loaded
    }

    pub(crate) fn file_status(&self) -> ProfileFileStatus {
        self.checker.status()
    }

    pub(crate) fn workers(&self) -> impl Iterator<Item = (&str, &WorkerProfile, &Registration)> {
        self.loaded
            .profile()
            .workers
            .iter()
            .zip(self.registrations.values())
            .map(|((id, worker), registration)| (id.as_str(), worker, registration))
    }
}

pub fn worker_diagnostics(
    worker: &WorkerProfile,
    registration: &Registration,
    observed_at: SampleTime,
) -> WorkerDiagnostics {
    let executor = worker
        .executor
        .enabled
        .then(|| registration.executor.as_ref().and_then(|source| source()))
        .flatten();
    let queue = registration.queue.as_ref().map_or_else(
        || QueueSnapshot::current(QueueValues::default(), observed_at),
        |source| source(),
    );
    WorkerDiagnostics {
        runtime: RUNTIME,
        executor: ExecutorDiagnostics::new(worker.executor, executor),
        queue: QueueDiagnostics::new(worker.queue, registration.queue_target, queue, observed_at),
        totals: registration.totals.snapshot(),
    }
}
