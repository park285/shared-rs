#[cfg(test)]
pub mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http::header::{CONTENT_TYPE, HeaderValue};
use http::{Response, StatusCode};
use serde::Serialize;

use crate::checker::ProfileFileChecker;
use crate::counters::{Counters, WorkerTotals};
use crate::diagnostics::{
    DiagnosticsEnvelope, ExecutorDiagnostics, ProfileDiagnostics, QueueDiagnostics,
    WorkerDiagnostics,
};
use crate::profile::{DurationMode, LoadedProfile, WorkerProfile};
use crate::sampler::{
    QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSnapshot, QueueSnapshotErrorCode,
    QueueSnapshotStatus, QueueValues,
};
use crate::tracker::ExecutorSnapshot;
use crate::{CONTRACT_VERSION, Error, epoch_ms};

pub const RUNTIME: &str = "rust";

pub type ExecutorSource = Box<dyn Fn() -> Option<ExecutorSnapshot> + Send + Sync>;
pub type QueueSource = Box<dyn Fn() -> QueueSnapshot + Send + Sync>;
pub type TotalsSource = Box<dyn Fn() -> WorkerTotals + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueBackend {
    Memory,
    Sqlite,
    Postgres,
    Valkey,
}

impl QueueBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::Valkey => "valkey",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueScope {
    Process,
    Shared,
}

impl QueueScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Shared => "shared",
        }
    }
}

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
        let failure =
            |problem: &str| Error::new(format!("workercontract: worker registry: {id}: {problem}"));
        let worker = self
            .loaded
            .profile()
            .workers
            .get(id)
            .ok_or_else(|| failure("unknown worker"))?;
        if self.registrations.contains_key(id) {
            return Err(failure("duplicate worker"));
        }
        registration_problem(worker, &registration)
            .map_or(Ok(()), |problem| Err(failure(problem)))?;
        self.registrations
            .insert(registration.worker_id.clone(), registration);
        Ok(())
    }

    pub fn seal(self) -> Result<Registry, Error> {
        let expected: Vec<&String> = self.loaded.profile().workers.keys().collect();
        if expected.is_empty() {
            return Err(Error::new(
                "workercontract: worker registry: profile must contain workers",
            ));
        }
        let actual: Vec<&String> = self.registrations.keys().collect();
        if actual != expected {
            return Err(Error::new(format!(
                "workercontract: worker registry: got workers {actual:?}, want {expected:?}"
            )));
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
) -> Option<&'static str> {
    let enabled = worker.executor.enabled;
    if enabled && registration.executor.is_none() {
        Some("executor snapshot source required")
    } else if registration.queue.is_none()
        && (registration.queue_target != QueueTarget::Memory || enabled)
    {
        Some("queue snapshot source required")
    } else if worker.executor.attempt_timeout.mode() == DurationMode::PerJob
        && !registration.per_job_deadline_validated
    {
        Some("per-job deadline storage is not validated")
    } else {
        None
    }
}

pub struct Registry {
    loaded: LoadedProfile,
    checker: Arc<ProfileFileChecker>,
    registrations: BTreeMap<String, Registration>,
}

impl Registry {
    pub fn diagnostics(&self, observed_at: SystemTime) -> DiagnosticsEnvelope {
        let file = self.checker.status();
        let profile = self.loaded.profile();
        let workers: BTreeMap<String, WorkerDiagnostics> = self
            .workers()
            .map(|(id, worker, registration)| {
                (
                    id.to_owned(),
                    worker_diagnostics(worker, registration, observed_at),
                )
            })
            .collect();
        DiagnosticsEnvelope {
            contract_version: CONTRACT_VERSION,
            service: profile.service.clone(),
            role: profile.role.clone(),
            observed_at_epoch_ms: epoch_ms(observed_at),
            complete: workers.values().all(|worker| {
                worker.executor.running_workers.is_some()
                    && worker.queue.snapshot_status == QueueSnapshotStatus::Current
            }),
            profile: ProfileDiagnostics {
                id: profile.profile_id.clone(),
                hash: self.loaded.hash().to_owned(),
                file_match: file.matches,
                file_checked_at_epoch_ms: file.checked_at_epoch_ms,
                file_error_code: file.error_code,
            },
            workers,
        }
    }

    pub fn response(&self, observed_at: SystemTime) -> Result<Response<Bytes>, Error> {
        let envelope = self.diagnostics(observed_at);
        let body = serde_json::to_vec(&envelope)
            .map_err(|error| Error::new(format!("workercontract: encode diagnostics: {error}")))?;
        let mut response = Response::new(Bytes::from(body));
        if !envelope.complete {
            *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        }
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(response)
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

fn worker_diagnostics(
    worker: &WorkerProfile,
    registration: &Registration,
    observed_at: SystemTime,
) -> WorkerDiagnostics {
    WorkerDiagnostics {
        runtime: RUNTIME,
        executor: executor_diagnostics(worker, registration),
        queue: queue_diagnostics(worker, registration, observed_at),
        totals: registration.totals.snapshot(),
    }
}

fn executor_diagnostics(
    worker: &WorkerProfile,
    registration: &Registration,
) -> ExecutorDiagnostics {
    let snapshot = if worker.executor.enabled {
        registration.executor.as_ref().and_then(|source| source())
    } else {
        Some(ExecutorSnapshot::default())
    };
    ExecutorDiagnostics {
        enabled: worker.executor.enabled,
        configured_workers: worker.executor.configured_workers,
        running_workers: snapshot.map(|snapshot| snapshot.running_workers),
        in_flight: snapshot.map(|snapshot| snapshot.in_flight),
        oldest_in_flight_age_ms: snapshot.map(|snapshot| snapshot.oldest_in_flight_age_ms),
    }
}

fn queue_diagnostics(
    worker: &WorkerProfile,
    registration: &Registration,
    observed_at: SystemTime,
) -> QueueDiagnostics {
    let snapshot = registration.queue.as_ref().map_or_else(
        || QueueSnapshot::current(QueueValues::default(), observed_at),
        |source| source(),
    );
    let snapshot = if stale(snapshot, observed_at) {
        QueueSnapshot::unavailable(
            QueueSnapshotErrorCode::Stale,
            snapshot.last_success_at_epoch_ms(),
        )
    } else {
        snapshot
    };
    QueueDiagnostics {
        backend: registration.queue_target.backend(),
        scope: registration.queue_target.scope(),
        bounded: worker.queue.capacity.items().is_some(),
        capacity: worker.queue.capacity.items(),
        depth: snapshot.depth(),
        oldest_queued_age_ms: snapshot.oldest_queued_age_ms(),
        snapshot_status: snapshot.status(),
        last_success_at_epoch_ms: snapshot.last_success_at_epoch_ms(),
        error_code: snapshot.error_code(),
    }
}

fn stale(snapshot: QueueSnapshot, observed_at: SystemTime) -> bool {
    let limit = QUEUE_SAMPLE_INTERVAL * 2 + QUEUE_SAMPLE_TIMEOUT;
    snapshot.status() == QueueSnapshotStatus::Current
        && snapshot
            .last_success_at_epoch_ms()
            .zip(observed_at.duration_since(UNIX_EPOCH).ok())
            .and_then(|(success, observed)| observed.checked_sub(Duration::from_millis(success)))
            .is_some_and(|age| age > limit)
}
