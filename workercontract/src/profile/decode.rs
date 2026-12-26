use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use jsonv::{RawJson, Syntax};
use serde::Deserialize;

use super::{
    AttemptTimeout, ExecutorProfile, Identity, PositiveDuration, Profile, QueueCapacity,
    QueueMaxAge, QueueProfile, WorkerProfile,
};
use crate::{
    CONTRACT_VERSION, MAX_CONFIGURED_WORKERS, MAX_FIXED_DURATION_MS, MAX_QUEUE_CAPACITY_ITEMS,
};

#[derive(Deserialize)]
struct RawProfile {
    contract_version: i64,
    service: String,
    role: String,
    profile_id: String,
    workers: BTreeMap<String, RawWorker>,
}

#[derive(Deserialize)]
struct RawWorker {
    executor: RawExecutor,
    queue: RawQueue,
    settings: RawJson,
}

#[derive(Deserialize)]
struct RawExecutor {
    enabled: bool,
    configured_workers: i64,
    attempt_timeout: RawDuration,
}

#[derive(Deserialize)]
struct RawQueue {
    capacity: RawCapacity,
    max_age: RawDuration,
}

#[derive(Deserialize)]
struct RawDuration {
    mode: String,
    milliseconds: Option<i64>,
}

#[derive(Deserialize)]
struct RawCapacity {
    mode: String,
    items: Option<i64>,
}

pub fn profile(raw: &[u8], identity: Identity<'_>) -> Result<Profile, String> {
    let raw: RawProfile = Syntax::STRICT_EXACT
        .from_bytes(raw)
        .map_err(|error| format!("decode profile: {error}"))?;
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
    if !worker.settings.as_str().starts_with('{') {
        return Err(format!("workers.{id}.settings: object required"));
    }
    let configured_workers = usize::try_from(worker.executor.configured_workers)
        .ok()
        .filter(|count| (1..=MAX_CONFIGURED_WORKERS).contains(count))
        .ok_or_else(|| format!("workers.{id}.executor.configured_workers: out of range"))?;
    let attempt_timeout = attempt_timeout(&worker.executor.attempt_timeout)
        .map_err(|problem| format!("workers.{id}.executor.attempt_timeout.{problem}"))?;
    let capacity = capacity(&worker.queue.capacity)
        .map_err(|problem| format!("workers.{id}.queue.capacity.{problem}"))?;
    let max_age = queue_max_age(&worker.queue.max_age)
        .map_err(|problem| format!("workers.{id}.queue.max_age.{problem}"))?;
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

fn fixed_duration(milliseconds: Option<i64>) -> Result<PositiveDuration, &'static str> {
    milliseconds
        .and_then(|value| u64::try_from(value).ok())
        .filter(|value| (1..=MAX_FIXED_DURATION_MS).contains(value))
        .and_then(PositiveDuration::from_millis)
        .ok_or("milliseconds: out of range")
}

fn attempt_timeout(raw: &RawDuration) -> Result<AttemptTimeout, &'static str> {
    match (raw.mode.as_str(), raw.milliseconds) {
        ("fixed", milliseconds) => fixed_duration(milliseconds).map(AttemptTimeout::Fixed),
        ("none", _) => Err("mode: none is not allowed"),
        ("per_job", None) => Ok(AttemptTimeout::PerJob),
        ("per_job", Some(_)) => Err("milliseconds: must be null"),
        _ => Err("mode: invalid"),
    }
}

fn queue_max_age(raw: &RawDuration) -> Result<QueueMaxAge, &'static str> {
    match (raw.mode.as_str(), raw.milliseconds) {
        ("fixed", milliseconds) => fixed_duration(milliseconds).map(QueueMaxAge::Fixed),
        ("per_job", None) => Ok(QueueMaxAge::PerJob),
        ("none", None) => Ok(QueueMaxAge::None),
        ("per_job" | "none", Some(_)) => Err("milliseconds: must be null"),
        _ => Err("mode: invalid"),
    }
}

fn capacity(raw: &RawCapacity) -> Result<QueueCapacity, &'static str> {
    match (raw.mode.as_str(), raw.items) {
        ("bounded", items) => items
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| (1..=MAX_QUEUE_CAPACITY_ITEMS).contains(value))
            .and_then(NonZeroUsize::new)
            .map(QueueCapacity::Bounded)
            .ok_or("items: out of range"),
        ("unbounded", None) => Ok(QueueCapacity::Unbounded),
        ("unbounded", Some(_)) => Err("items: must be null"),
        _ => Err("mode: invalid"),
    }
}

fn roster(workers: &BTreeMap<String, WorkerProfile>, identity: Identity<'_>) -> Result<(), String> {
    let mut expected = Cow::Borrowed(identity.worker_ids);
    if !expected.is_sorted() {
        expected.to_mut().sort_unstable();
    }
    let actual = workers.keys().map(String::as_str);
    if actual.clone().eq(expected.iter().copied()) {
        return Ok(());
    }
    let actual: Vec<_> = actual.collect();
    Err(format!("workers: got {actual:?}, want {expected:?}"))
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
