use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{
    CapacityPolicy, DurationPolicy, ExecutorProfile, Identity, Profile, QueueProfile, WorkerProfile,
};
use crate::{
    CONTRACT_VERSION, MAX_CONFIGURED_WORKERS, MAX_FIXED_DURATION_MS, MAX_QUEUE_CAPACITY_ITEMS,
    exact,
};

#[derive(Deserialize, Serialize)]
struct RawProfile {
    contract_version: i64,
    service: String,
    role: String,
    profile_id: String,
    workers: BTreeMap<String, RawWorker>,
}

#[derive(Deserialize, Serialize)]
struct RawWorker {
    executor: RawExecutor,
    queue: RawQueue,
    settings: serde_json::Value,
}

#[derive(Deserialize, Serialize)]
struct RawExecutor {
    enabled: bool,
    configured_workers: i64,
    attempt_timeout: RawDuration,
}

#[derive(Deserialize, Serialize)]
struct RawQueue {
    capacity: RawCapacity,
    max_age: RawDuration,
}

#[derive(Deserialize, Serialize)]
struct RawDuration {
    mode: String,
    milliseconds: Option<i64>,
}

#[derive(Deserialize, Serialize)]
struct RawCapacity {
    mode: String,
    items: Option<i64>,
}

pub fn profile(raw: &[u8], identity: Identity<'_>) -> Result<Profile, String> {
    let text =
        std::str::from_utf8(raw).map_err(|_| "validate JSON document: invalid UTF-8".to_owned())?;
    jsonv::validate(text).map_err(|error| format!("validate JSON document: {error}"))?;
    let document: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("decode profile: {error}"))?;
    let raw: RawProfile = exact::decode(&document, "profile")?;
    if raw.contract_version != i64::from(CONTRACT_VERSION) {
        return Err(format!(
            "contract_version: got {}, want {CONTRACT_VERSION}",
            raw.contract_version
        ));
    }
    if raw.service != identity.service || raw.role != identity.role {
        return Err(format!(
            "profile identity: got {}/{}, want {}/{}",
            raw.service, raw.role, identity.service, identity.role
        ));
    }
    if !canonical_profile_id(&raw.profile_id) {
        return Err("profile_id: non-canonical value".to_owned());
    }
    let workers = raw
        .workers
        .into_iter()
        .map(|(id, worker)| worker_entry(id, worker))
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    roster(&workers, identity)?;
    Ok(Profile {
        service: raw.service,
        role: raw.role,
        profile_id: raw.profile_id,
        workers,
    })
}

fn worker_entry(id: String, worker: RawWorker) -> Result<(String, WorkerProfile), String> {
    if !canonical_worker_id(&id) {
        return Err(format!("worker id {id:?}: non-canonical value"));
    }
    let worker = validate_worker(&id, worker)?;
    Ok((id, worker))
}

fn validate_worker(id: &str, worker: RawWorker) -> Result<WorkerProfile, String> {
    let prefix = format!("workers.{id}");
    if !worker.settings.is_object() {
        return Err(format!("{prefix}.settings: object required"));
    }
    let configured_workers = usize::try_from(worker.executor.configured_workers)
        .ok()
        .filter(|count| (1..=MAX_CONFIGURED_WORKERS).contains(count))
        .ok_or_else(|| format!("{prefix}.executor.configured_workers: out of range"))?;
    let attempt_timeout = duration(
        &worker.executor.attempt_timeout,
        false,
        &format!("{prefix}.executor.attempt_timeout"),
    )?;
    let capacity = capacity(&worker.queue.capacity, &format!("{prefix}.queue.capacity"))?;
    let max_age = duration(
        &worker.queue.max_age,
        true,
        &format!("{prefix}.queue.max_age"),
    )?;
    Ok(WorkerProfile {
        executor: ExecutorProfile {
            enabled: worker.executor.enabled,
            configured_workers,
            attempt_timeout,
        },
        queue: QueueProfile { capacity, max_age },
        settings: worker.settings,
    })
}

fn duration(raw: &RawDuration, allow_none: bool, field: &str) -> Result<DurationPolicy, String> {
    match (raw.mode.as_str(), raw.milliseconds) {
        ("fixed", milliseconds) => milliseconds
            .and_then(|value| u64::try_from(value).ok())
            .filter(|value| (1..=MAX_FIXED_DURATION_MS).contains(value))
            .map(|value| DurationPolicy::Fixed(Duration::from_millis(value)))
            .ok_or_else(|| format!("{field}.milliseconds: out of range")),
        ("none", _) if !allow_none => Err(format!("{field}.mode: none is not allowed")),
        ("per_job", None) => Ok(DurationPolicy::PerJob),
        ("none", None) => Ok(DurationPolicy::None),
        ("per_job" | "none", Some(_)) => Err(format!("{field}.milliseconds: must be null")),
        _ => Err(format!("{field}.mode: invalid")),
    }
}

fn capacity(raw: &RawCapacity, field: &str) -> Result<CapacityPolicy, String> {
    match (raw.mode.as_str(), raw.items) {
        ("bounded", items) => items
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| (1..=MAX_QUEUE_CAPACITY_ITEMS).contains(value))
            .map(CapacityPolicy::Bounded)
            .ok_or_else(|| format!("{field}.items: out of range")),
        ("unbounded", None) => Ok(CapacityPolicy::Unbounded),
        ("unbounded", Some(_)) => Err(format!("{field}.items: must be null")),
        _ => Err(format!("{field}.mode: invalid")),
    }
}

fn roster(workers: &BTreeMap<String, WorkerProfile>, identity: Identity<'_>) -> Result<(), String> {
    let mut expected = identity.worker_ids.to_vec();
    expected.sort_unstable();
    let actual: Vec<&str> = workers.keys().map(String::as_str).collect();
    if actual == expected {
        Ok(())
    } else {
        Err(format!("workers: got {actual:?}, want {expected:?}"))
    }
}

fn canonical_profile_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    matches!(bytes.first(), Some(b'a'..=b'z' | b'0'..=b'9'))
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

fn canonical_worker_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    matches!(bytes.first(), Some(b'a'..=b'z'))
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}
