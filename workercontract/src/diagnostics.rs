use std::collections::BTreeMap;
use std::time::SystemTime;

use serde::Serialize;

use crate::checker::ProfileFileStatus;
use crate::counters::WorkerTotals;
use crate::profile::{ExecutorProfile, LoadedProfile, ProfileFileErrorCode, QueueProfile};
use crate::sampler::{
    QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSnapshot, QueueSnapshotErrorCode,
    QueueSnapshotStatus,
};
use crate::tracker::ExecutorSnapshot;
use crate::{
    contract::CONTRACT_VERSION,
    time::{SampleTime, unix_milli},
};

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsEnvelope {
    pub contract_version: u32,
    pub service: String,
    pub role: String,
    pub observed_at_epoch_ms: i64,
    pub complete: bool,
    pub profile: ProfileDiagnostics,
    pub workers: BTreeMap<String, WorkerDiagnostics>,
}

impl DiagnosticsEnvelope {
    pub fn new(
        loaded: &LoadedProfile,
        file: ProfileFileStatus,
        observed_at: SystemTime,
        workers: BTreeMap<String, WorkerDiagnostics>,
    ) -> Self {
        let profile = loaded.profile();
        Self {
            contract_version: CONTRACT_VERSION,
            service: profile.service.clone(),
            role: profile.role.clone(),
            observed_at_epoch_ms: unix_milli(observed_at),
            complete: workers.values().all(|worker| {
                worker.executor.running_workers.is_some()
                    && worker.queue.snapshot_status == QueueSnapshotStatus::Current
            }),
            profile: ProfileDiagnostics {
                id: profile.profile_id.clone(),
                hash: loaded.hash().to_owned(),
                file_match: file.matches,
                file_checked_at_epoch_ms: file.checked_at_epoch_ms,
                file_error_code: file.error_code,
            },
            workers,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDiagnostics {
    pub id: String,
    pub hash: String,
    pub file_match: bool,
    pub file_checked_at_epoch_ms: i64,
    pub file_error_code: Option<ProfileFileErrorCode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerDiagnostics {
    pub runtime: &'static str,
    pub executor: ExecutorDiagnostics,
    pub queue: QueueDiagnostics,
    pub totals: WorkerTotals,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorDiagnostics {
    pub enabled: bool,
    pub configured_workers: usize,
    pub running_workers: Option<u64>,
    pub in_flight: Option<u64>,
    pub oldest_in_flight_age_ms: Option<u64>,
}

impl ExecutorDiagnostics {
    pub fn new(profile: ExecutorProfile, observed: Option<ExecutorSnapshot>) -> Self {
        let snapshot = if profile.enabled {
            observed
        } else {
            Some(ExecutorSnapshot::default())
        };
        Self {
            enabled: profile.enabled,
            configured_workers: profile.configured_workers,
            running_workers: snapshot.map(|snapshot| snapshot.running_workers),
            in_flight: snapshot.map(|snapshot| snapshot.in_flight),
            oldest_in_flight_age_ms: snapshot.map(|snapshot| snapshot.oldest_in_flight_age_ms),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueDiagnostics {
    pub backend: QueueBackend,
    pub scope: QueueScope,
    pub bounded: bool,
    pub capacity: Option<usize>,
    pub depth: Option<u64>,
    pub oldest_queued_age_ms: Option<u64>,
    pub snapshot_status: QueueSnapshotStatus,
    pub last_success_at_epoch_ms: Option<i64>,
    pub error_code: Option<QueueSnapshotErrorCode>,
}

impl QueueDiagnostics {
    pub fn new(
        profile: QueueProfile,
        target: QueueTarget,
        latest: QueueSnapshot,
        observed_at: SampleTime,
    ) -> Self {
        let snapshot = if stale(latest, observed_at) {
            QueueSnapshot::unavailable(
                QueueSnapshotErrorCode::Stale,
                latest.last_success_at_epoch_ms(),
            )
        } else {
            latest
        };
        let capacity = profile.capacity.items();
        Self {
            backend: target.backend(),
            scope: target.scope(),
            bounded: capacity.is_some(),
            capacity,
            depth: snapshot.depth(),
            oldest_queued_age_ms: snapshot.oldest_queued_age_ms(),
            snapshot_status: snapshot.status(),
            last_success_at_epoch_ms: snapshot.last_success_at_epoch_ms(),
            error_code: snapshot.error_code(),
        }
    }
}

fn stale(snapshot: QueueSnapshot, observed_at: SampleTime) -> bool {
    let limit = QUEUE_SAMPLE_INTERVAL * 2 + QUEUE_SAMPLE_TIMEOUT;
    snapshot.status() == QueueSnapshotStatus::Current
        && snapshot
            .last_success_mono()
            .and_then(|success| observed_at.mono.checked_duration_since(success))
            .is_some_and(|age| age > limit)
}
