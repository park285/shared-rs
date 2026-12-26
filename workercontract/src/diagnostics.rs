use std::collections::BTreeMap;

use serde::Serialize;

use crate::counters::WorkerTotals;
use crate::profile::ProfileFileErrorCode;
use crate::sampler::{QueueSnapshotErrorCode, QueueSnapshotStatus};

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
