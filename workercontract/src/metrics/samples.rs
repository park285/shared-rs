use super::{Family, MetricValue};
use crate::diagnostics::WorkerDiagnostics;
use crate::profile::{Profile, WorkerProfile};
use crate::registry::{RUNTIME, Registry, worker_diagnostics};
use crate::sampler::QueueSnapshotStatus;
use crate::{CONTRACT_VERSION, SampleTime};

pub(super) type Label<'a> = (&'static str, &'a str);
pub(super) const QUEUE_BACKEND: &str = "queue_backend";

pub(super) struct WorkerObservation<'a> {
    id: &'a str,
    worker: &'a WorkerProfile,
    diagnostics: WorkerDiagnostics,
}

pub(super) fn observe(
    registry: &Registry,
    at: SampleTime,
) -> impl Iterator<Item = WorkerObservation<'_>> {
    registry
        .workers()
        .map(move |(id, worker, registration)| WorkerObservation {
            id,
            worker,
            diagnostics: worker_diagnostics(worker, registration, at),
        })
}

pub(super) fn process_labels(profile: &Profile) -> [Label<'_>; 3] {
    [
        ("runtime", RUNTIME),
        ("stack_role", &profile.role),
        ("stack_service", &profile.service),
    ]
}

pub(super) fn profile_samples<E>(
    registry: &Registry,
    mut emit: impl FnMut(Family, &[Label<'_>], MetricValue) -> Result<(), E>,
) -> Result<(), E> {
    let profile = registry.loaded().profile();
    let file = registry.file_status();
    let process = process_labels(profile);
    let [runtime, role, service] = process;
    let mut buf = itoa::Buffer::new();
    let identity = [
        ("contract_version", buf.format(CONTRACT_VERSION)),
        ("profile_hash", registry.loaded().hash()),
        ("profile_id", &profile.profile_id),
        runtime,
        role,
        service,
    ];
    emit(Family::ProfileInfo, &identity, MetricValue::Count(1))?;
    emit(
        Family::ProfileFileMatch,
        &process,
        MetricValue::Flag(file.matches),
    )?;
    emit(
        Family::ProfileFileLastCheck,
        &process,
        MetricValue::Timestamp {
            millis: file.checked_at_epoch_ms,
        },
    )
}

impl WorkerObservation<'_> {
    pub(super) const fn queue_labels(&self) -> [Label<'static>; 2] {
        [
            (QUEUE_BACKEND, self.diagnostics.queue.backend.as_str()),
            ("queue_scope", self.diagnostics.queue.scope.as_str()),
        ]
    }

    pub(super) const fn id_label(&self) -> Label<'_> {
        ("worker", self.id)
    }

    pub(super) fn samples<E>(
        &self,
        family: Family,
        mut emit: impl FnMut(&[Label<'_>], MetricValue) -> Result<(), E>,
    ) -> Result<(), E> {
        let totals = &self.diagnostics.totals;
        match family {
            Family::PolicyInfo => {
                let labels = [
                    (
                        "attempt_timeout_mode",
                        self.worker.executor.attempt_timeout.mode().as_str(),
                    ),
                    ("queue_age_mode", self.worker.queue.max_age.mode().as_str()),
                ];
                emit(&labels, MetricValue::Count(1))?;
            }
            Family::Admissions => {
                for (result, count) in totals.admissions.entries() {
                    emit(&[("result", result.as_str())], MetricValue::Count(count))?;
                }
            }
            Family::Attempts => {
                for (outcome, count) in totals.attempts.entries() {
                    emit(&[("outcome", outcome.as_str())], MetricValue::Count(count))?;
                }
            }
            Family::Discarded => {
                for (reason, count) in totals.discarded.entries() {
                    emit(&[("reason", reason.as_str())], MetricValue::Count(count))?;
                }
            }
            _ => {
                if let Some(value) = scalar_worker_value(family, self) {
                    emit(&[], value)?;
                }
            }
        }
        Ok(())
    }
}

fn scalar_worker_value(family: Family, entry: &WorkerObservation<'_>) -> Option<MetricValue> {
    let exec = &entry.diagnostics.executor;
    let queue = &entry.diagnostics.queue;
    match family {
        Family::Enabled => Some(MetricValue::Flag(exec.enabled)),
        Family::ConfiguredWorkers => Some(MetricValue::Count(exec.configured_workers as u64)),
        Family::RunningWorkers => {
            running_tuple(entry).map(|(running, _, _)| MetricValue::Count(running))
        }
        Family::InFlight => {
            running_tuple(entry).map(|(_, in_flight, _)| MetricValue::Count(in_flight))
        }
        Family::OldestInFlightAge => {
            running_tuple(entry).map(|(_, _, oldest)| MetricValue::Seconds { millis: oldest })
        }
        Family::AttemptTimeout => entry
            .worker
            .executor
            .attempt_timeout
            .fixed()
            .map(|timeout| MetricValue::Seconds {
                millis: timeout.as_millis(),
            }),
        Family::MaxQueueAge => {
            entry
                .worker
                .queue
                .max_age
                .fixed()
                .map(|max_age| MetricValue::Seconds {
                    millis: max_age.as_millis(),
                })
        }
        Family::QueueBounded => Some(MetricValue::Flag(queue.bounded)),
        Family::QueueCapacity => queue.capacity.map(|cap| MetricValue::Count(cap as u64)),
        Family::QueueDepth => queue
            .depth
            .zip(queue.oldest_queued_age_ms)
            .map(|(depth, _)| MetricValue::Count(depth)),
        Family::OldestQueuedAge => queue
            .depth
            .zip(queue.oldest_queued_age_ms)
            .map(|(_, age)| MetricValue::Seconds { millis: age }),
        Family::QueueSnapshotSuccess => Some(MetricValue::Flag(
            queue.snapshot_status == QueueSnapshotStatus::Current,
        )),
        Family::QueueSnapshotLastSuccess => queue
            .last_success_at_epoch_ms
            .map(|millis| MetricValue::Timestamp { millis }),
        _ => None,
    }
}

const fn running_tuple(entry: &WorkerObservation<'_>) -> Option<(u64, u64, u64)> {
    let exec = &entry.diagnostics.executor;
    match (
        exec.running_workers,
        exec.in_flight,
        exec.oldest_in_flight_age_ms,
    ) {
        (Some(running), Some(in_flight), Some(oldest)) => Some((running, in_flight, oldest)),
        _ => None,
    }
}
