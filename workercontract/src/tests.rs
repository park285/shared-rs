use crate::time::unix_milli;
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use tempfile::TempDir;

use crate::profile::load_profile_file;
use crate::{
    AttemptTimeout, Error, ExecutorProfile, Identity, LoadedProfile, PositiveDuration,
    QueueCapacity, QueueMaxAge, QueueProfile, SampleTime,
};

pub const CHATBOT_WORKERS: [&str; 5] =
    ["webhook_inbox", "command", "draw", "summary", "compaction"];
pub const CHATBOT: Identity<'static> = Identity {
    service: "chatbotrs",
    role: "bot",
    worker_ids: &CHATBOT_WORKERS,
};
pub const VALID_HASH: &str = "aecfd614dca04ea45c3ea0f85db5d13d0f8a8b9a7c4f3b88e8a588afda617b02";

fn epoch_time(millis: i64) -> Option<SystemTime> {
    let offset = Duration::from_millis(millis.unsigned_abs());
    if millis < 0 {
        UNIX_EPOCH.checked_sub(offset)
    } else {
        UNIX_EPOCH.checked_add(offset)
    }
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/stack-worker-contract/v1")
        .join(name)
}

pub fn valid_profile_path() -> PathBuf {
    fixture("valid-profile-chatbotrs.json")
}

pub fn valid_profile_text() -> String {
    fs::read_to_string(valid_profile_path()).unwrap()
}

pub fn at(millis: i64) -> SystemTime {
    epoch_time(millis).expect("representable time")
}

pub fn sample_at(millis: i64) -> SampleTime {
    const BASE_MS: i64 = -1_000_000_000;
    static BASE_MONO: OnceLock<Instant> = OnceLock::new();
    let base_mono = *BASE_MONO.get_or_init(Instant::now);
    assert!(millis >= BASE_MS);
    SampleTime::new(
        at(millis),
        base_mono + Duration::from_millis(millis.abs_diff(BASE_MS)),
    )
}

pub fn write_file(dir: &TempDir, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, contents).unwrap();
    path
}

pub fn worker(enabled: bool, settings: &str) -> String {
    format!(
        r#"{{"executor":{{"enabled":{enabled},"configured_workers":1,"attempt_timeout":{{"mode":"fixed","milliseconds":1000}}}},"queue":{{"capacity":{{"mode":"bounded","items":10}},"max_age":{{"mode":"fixed","milliseconds":1000}}}},"settings":{settings}}}"#
    )
}

pub fn profile_text(workers: &[(&str, String)]) -> String {
    let body: Vec<String> = workers
        .iter()
        .map(|(id, worker)| format!("\"{id}\":{worker}"))
        .collect();
    format!(
        r#"{{"contract_version":1,"service":"svc","role":"worker","profile_id":"test-profile","workers":{{{}}}}}"#,
        body.join(",")
    )
}

pub fn load_workers(workers: &[(&str, String)]) -> Result<LoadedProfile, Error> {
    let dir = TempDir::new().unwrap();
    let ids: Vec<&str> = workers.iter().map(|(id, _)| *id).collect();
    let path = write_file(&dir, "profile.json", profile_text(workers));
    load_profile_file(
        path,
        Identity {
            service: "svc",
            role: "worker",
            worker_ids: &ids,
        },
    )
}

#[test]
fn every_negative_fixture_is_rejected() {
    let mut rejected = Vec::new();
    for entry in fs::read_dir(fixture("")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("invalid-") {
            assert!(
                load_profile_file(&path, CHATBOT).is_err(),
                "{name} accepted"
            );
            rejected.push(name);
        }
    }
    assert_eq!(rejected.len(), 17, "{rejected:?}");
}

#[test]
fn valid_fixture_loads_policies_hash_and_summary() {
    let loaded = load_profile_file(valid_profile_path(), CHATBOT).unwrap();
    assert_eq!(loaded.hash(), VALID_HASH);
    let workers = &loaded.profile().workers;
    assert_eq!(
        workers["webhook_inbox"].executor,
        ExecutorProfile {
            enabled: true,
            configured_workers: 16,
            attempt_timeout: AttemptTimeout::Fixed(PositiveDuration::from_millis(120_000).unwrap()),
        }
    );
    assert_eq!(
        workers["webhook_inbox"].queue,
        QueueProfile {
            capacity: QueueCapacity::Unbounded,
            max_age: QueueMaxAge::Fixed(PositiveDuration::from_millis(600_000).unwrap()),
        }
    );
    assert_eq!(
        workers["command"].executor.attempt_timeout,
        AttemptTimeout::PerJob
    );
    assert_eq!(
        workers["command"].queue.capacity,
        QueueCapacity::Bounded(NonZeroUsize::new(100).unwrap())
    );
    assert_eq!(
        serde_json::to_value(loaded.identity_summary()).unwrap(),
        json!({
            "contractVersion": 1,
            "service": "chatbotrs",
            "role": "bot",
            "profileId": "chatbotrs-contract-fixture",
            "profileHash": VALID_HASH,
            "workers": ["command", "compaction", "draw", "summary", "webhook_inbox"],
        })
    );
}

#[test]
fn unix_milli_handles_positive_and_pre_epoch_floor() {
    assert_eq!(unix_milli(UNIX_EPOCH), 0);
    assert_eq!(unix_milli(UNIX_EPOCH + Duration::from_millis(1234)), 1234);
    assert_eq!(unix_milli(UNIX_EPOCH - Duration::from_millis(1500)), -1500);
    assert_eq!(unix_milli(UNIX_EPOCH - Duration::from_nanos(1)), -1);
}
