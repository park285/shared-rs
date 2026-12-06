use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::StatusCode;
use http::header::CONTENT_TYPE;
use serde_json::Value;

use super::{QueueScope, QueueTarget, Registration, Registry, RegistryBuilder, Totals};
use crate::counters::{AdmissionTotals, AttemptTotals, DiscardTotals, WorkerTotals};
use crate::diagnostics::QueueDiagnostics;
use crate::profile::load_profile_file;
use crate::sampler::{QueueSnapshot, QueueSnapshotErrorCode, QueueSnapshotStatus, QueueValues};
use crate::tests::{CHATBOT, at, fixture, load_workers, sample_at, valid_profile_path, worker};
use crate::tracker::ExecutorSnapshot;
use crate::{LoadedProfile, ProfileFileChecker, SampleTime};

pub const OBSERVED: i64 = 1_787_126_400_000;

pub fn running(workers: u64, in_flight: u64, oldest: u64) -> super::ExecutorSource {
    let snapshot = ExecutorSnapshot {
        running_workers: workers,
        in_flight,
        oldest_in_flight_age_ms: oldest,
    };
    Box::new(move || Some(snapshot))
}

pub fn memory(id: &str, executor: Option<super::ExecutorSource>) -> Registration {
    Registration {
        worker_id: id.to_owned(),
        queue_target: QueueTarget::Memory,
        per_job_deadline_validated: true,
        executor,
        queue: Some(Box::new(|| {
            QueueSnapshot::current(QueueValues::default(), sample_at(OBSERVED))
        })),
        totals: Totals::Counters(Arc::default()),
    }
}

fn builder(loaded: LoadedProfile) -> RegistryBuilder {
    let checker = Arc::new(ProfileFileChecker::new(&loaded, at(OBSERVED - 1_000)));
    RegistryBuilder::new(loaded, checker)
}

fn webhook_totals() -> WorkerTotals {
    WorkerTotals {
        admissions: AdmissionTotals {
            accepted: 100,
            duplicate: 2,
            rejected: 1,
            ..AdmissionTotals::default()
        },
        attempts: AttemptTotals {
            success: 95,
            failed: 2,
            timeout: 1,
            ..AttemptTotals::default()
        },
        discarded: DiscardTotals {
            stale: 1,
            shutdown: 0,
        },
    }
}

pub fn fixture_registry() -> Registry {
    let mut builder = builder(load_profile_file(valid_profile_path(), CHATBOT).unwrap());
    builder
        .register(Registration {
            queue_target: QueueTarget::Postgres(QueueScope::Shared),
            queue: Some(Box::new(|| {
                QueueSnapshot::unavailable(QueueSnapshotErrorCode::Failed, Some(OBSERVED - 16_000))
            })),
            totals: Totals::Snapshot(Box::new(webhook_totals)),
            ..memory("webhook_inbox", Some(running(16, 2, 481)))
        })
        .unwrap();
    for registration in [
        memory("command", Some(running(10, 0, 0))),
        memory("draw", Some(Box::new(|| None))),
        memory("summary", Some(running(4, 0, 0))),
        memory("compaction", Some(running(2, 0, 0))),
    ] {
        builder.register(registration).unwrap();
    }
    builder.seal().unwrap()
}

#[test]
fn diagnostics_match_the_canonical_envelope() {
    let text = std::fs::read_to_string(fixture("valid-envelope-chatbotrs.json")).unwrap();
    let mut expected: Value = serde_json::from_str(&text).unwrap();
    for worker in expected["workers"].as_object_mut().unwrap().values_mut() {
        worker["runtime"] = Value::from("rust");
    }
    let actual = serde_json::to_value(fixture_registry().diagnostics(sample_at(OBSERVED))).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn response_is_a_json_503_until_every_observation_is_current() {
    let response = fixture_registry().response(sample_at(OBSERVED)).unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
    let body: Value = serde_json::from_slice(response.body()).unwrap();
    assert_eq!(body["complete"], false);
    let loaded = load_workers(&[("solo", worker(false, "{}"))]).unwrap();
    let mut builder = builder(loaded);
    builder.register(memory("solo", None)).unwrap();
    let registry = builder.seal().unwrap();
    let response = registry.response(sample_at(OBSERVED)).unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(response.body()).unwrap();
    assert_eq!(body["workers"]["solo"]["executor"]["runningWorkers"], 0);
}

#[test]
fn registration_needs_matching_sources_and_policies() {
    let loaded = load_profile_file(valid_profile_path(), CHATBOT).unwrap();
    let mut registry = builder(loaded);
    let rejected = [
        memory("unknown", Some(running(1, 0, 0))),
        memory("draw", None),
        Registration {
            queue: None,
            ..memory("draw", Some(running(1, 0, 0)))
        },
        Registration {
            per_job_deadline_validated: false,
            ..memory("command", Some(running(1, 0, 0)))
        },
    ];
    for registration in rejected {
        let id = registration.worker_id.clone();
        assert!(registry.register(registration).is_err(), "{id}");
    }
    registry
        .register(memory("draw", Some(running(1, 0, 0))))
        .unwrap();
    assert!(
        registry
            .register(memory("draw", Some(running(1, 0, 0))))
            .is_err()
    );
    assert!(builder_with(&["draw"]).seal().is_err());
    assert!(builder(load_workers(&[]).unwrap()).seal().is_err());
}

fn builder_with(ids: &[&str]) -> RegistryBuilder {
    let mut registry = builder(load_profile_file(valid_profile_path(), CHATBOT).unwrap());
    for id in ids {
        registry
            .register(memory(id, Some(running(1, 0, 0))))
            .unwrap();
    }
    registry
}

#[test]
fn disabled_memory_workers_need_no_sources() {
    let loaded = load_workers(&[("solo", worker(false, "{}"))]).unwrap();
    let mut registry = builder(loaded);
    registry
        .register(Registration {
            queue: None,
            ..memory("solo", None)
        })
        .unwrap();
    let diagnostics = registry.seal().unwrap().diagnostics(sample_at(OBSERVED));
    let solo = &diagnostics.workers["solo"];
    assert!(diagnostics.complete);
    assert_eq!(solo.executor.in_flight, Some(0));
    assert_eq!(solo.queue.depth, Some(0));
    assert_eq!(solo.queue.last_success_at_epoch_ms, Some(OBSERVED));
}

fn shared_queue(state: &Arc<Mutex<QueueSnapshot>>) -> Registry {
    let loaded = load_workers(&[("solo", worker(true, "{}"))]).unwrap();
    let mut registry = builder(loaded);
    let state = Arc::clone(state);
    registry
        .register(Registration {
            queue: Some(Box::new(move || *state.lock().unwrap())),
            ..memory("solo", Some(running(1, 0, 0)))
        })
        .unwrap();
    registry.seal().unwrap()
}

#[test]
fn staleness_starts_after_thirty_two_seconds_and_recovers() {
    let values = QueueValues {
        depth: 4,
        oldest_queued_age: Duration::from_millis(900),
    };
    let base = sample_at(OBSERVED);
    let shared = Arc::new(Mutex::new(QueueSnapshot::current(values, base)));
    let registry = shared_queue(&shared);
    let queue = |offset: Duration| registry.diagnostics(base + offset).workers["solo"].queue;
    let current = queue(Duration::ZERO);
    let stale = QueueDiagnostics {
        depth: None,
        oldest_queued_age_ms: None,
        snapshot_status: QueueSnapshotStatus::Unavailable,
        error_code: Some(QueueSnapshotErrorCode::Stale),
        ..current
    };
    let limit = Duration::from_secs(32);
    let tick = Duration::from_nanos(1);
    let observed = [
        Duration::from_nanos(31_999_999_999),
        limit,
        limit + tick,
        Duration::from_secs(40),
    ]
    .map(queue);
    assert_eq!(observed, [current, current, stale, stale]);
    let recovered = base + Duration::from_secs(41);
    *shared.lock().unwrap() = QueueSnapshot::current(QueueValues::default(), recovered);
    assert_eq!(
        queue(Duration::from_secs(41)).snapshot_status,
        QueueSnapshotStatus::Current
    );
}

#[test]
fn staleness_ignores_wall_clock_jumps() {
    let base = sample_at(OBSERVED);
    let shared = Arc::new(Mutex::new(QueueSnapshot::current(
        QueueValues::default(),
        base,
    )));
    let registry = shared_queue(&shared);
    let forward_wall_jump = SampleTime::new(
        base.wall + Duration::from_secs(3_600),
        base.mono + Duration::from_secs(1),
    );
    assert_eq!(
        registry.diagnostics(forward_wall_jump).workers["solo"]
            .queue
            .snapshot_status,
        QueueSnapshotStatus::Current
    );
    let backward_wall_jump = SampleTime::new(
        base.wall - Duration::from_secs(3_600),
        base.mono + Duration::from_secs(33),
    );
    assert_eq!(
        registry.diagnostics(backward_wall_jump).workers["solo"]
            .queue
            .error_code,
        Some(QueueSnapshotErrorCode::Stale)
    );
}

#[test]
fn an_unavailable_executor_nulls_only_its_own_values() {
    let available = Arc::new(AtomicBool::new(false));
    let loaded = load_workers(&[("solo", worker(true, "{}"))]).unwrap();
    let mut registry = builder(loaded);
    let source = Arc::clone(&available);
    registry
        .register(memory(
            "solo",
            Some(Box::new(move || {
                source
                    .load(Ordering::SeqCst)
                    .then_some(ExecutorSnapshot::default())
            })),
        ))
        .unwrap();
    let registry = registry.seal().unwrap();
    let diagnostics = registry.diagnostics(sample_at(OBSERVED));
    let executor = diagnostics.workers["solo"].executor;
    assert!(!diagnostics.complete);
    assert_eq!(
        (
            executor.running_workers,
            executor.in_flight,
            executor.oldest_in_flight_age_ms
        ),
        (None, None, None)
    );
    assert_eq!(diagnostics.workers["solo"].queue.depth, Some(0));
    available.store(true, Ordering::SeqCst);
    assert!(registry.diagnostics(sample_at(OBSERVED)).complete);
}

#[test]
fn registration_failures_keep_their_wording() {
    let mut registry = builder(load_profile_file(valid_profile_path(), CHATBOT).unwrap());
    registry
        .register(memory("draw", Some(running(1, 0, 0))))
        .unwrap();
    let mut failures: Vec<String> = [
        memory("unknown", Some(running(1, 0, 0))),
        memory("draw", Some(running(1, 0, 0))),
        memory("command", None),
    ]
    .into_iter()
    .map(|registration| registry.register(registration).unwrap_err().to_string())
    .collect();
    failures.extend(
        [registry, builder(load_workers(&[]).unwrap())]
            .map(|builder| builder.seal().err().unwrap().to_string()),
    );
    assert_eq!(
        failures,
        [
            "workercontract: worker registry: unknown: unknown worker",
            "workercontract: worker registry: draw: duplicate worker",
            "workercontract: worker registry: command: executor snapshot source required",
            r#"workercontract: worker registry: got workers ["draw"], want ["command", "compaction", "draw", "summary", "webhook_inbox"]"#,
            "workercontract: worker registry: profile must contain workers",
        ]
    );
}
