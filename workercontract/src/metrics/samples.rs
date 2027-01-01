use std::fmt::NumBuffer;

use super::descriptor::{Family, MetricValue};
use crate::diagnostics::{DiagnosticsEnvelope, WorkerDiagnostics};
use crate::profile::{Profile, WorkerProfile};
use crate::registry::{RUNTIME, Registry, worker_diagnostics};
use crate::sampler::QueueSnapshotStatus;
use crate::{contract::CONTRACT_VERSION, time::SampleTime};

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

pub(super) fn recorded<'a>(
    envelope: &'a DiagnosticsEnvelope,
    profile: &'a Profile,
) -> impl Iterator<Item = WorkerObservation<'a>> {
    envelope
        .workers
        .iter()
        .zip(profile.workers.values())
        .map(|((id, diagnostics), worker)| WorkerObservation {
            id,
            worker,
            diagnostics: *diagnostics,
        })
}

pub(super) struct ProfileObservation<'a> {
    pub(super) process: [Label<'a>; 3],
    id: &'a str,
    hash: &'a str,
    file_match: bool,
    file_checked_at_epoch_ms: i64,
}

const fn process_labels<'a>(role: &'a str, service: &'a str) -> [Label<'a>; 3] {
    [
        ("runtime", RUNTIME),
        ("stack_role", role),
        ("stack_service", service),
    ]
}

impl<'a> From<&'a Registry> for ProfileObservation<'a> {
    fn from(registry: &'a Registry) -> Self {
        let profile = registry.loaded().profile();
        let file = registry.file_status();
        Self {
            process: process_labels(&profile.role, &profile.service),
            id: &profile.profile_id,
            hash: registry.loaded().hash(),
            file_match: file.matches,
            file_checked_at_epoch_ms: file.checked_at_epoch_ms,
        }
    }
}

impl<'a> From<&'a DiagnosticsEnvelope> for ProfileObservation<'a> {
    fn from(envelope: &'a DiagnosticsEnvelope) -> Self {
        Self {
            process: process_labels(&envelope.role, &envelope.service),
            id: &envelope.profile.id,
            hash: &envelope.profile.hash,
            file_match: envelope.profile.file_match,
            file_checked_at_epoch_ms: envelope.profile.file_checked_at_epoch_ms,
        }
    }
}

impl ProfileObservation<'_> {
    pub(super) fn samples<E>(
        &self,
        mut emit: impl FnMut(Family, &[Label<'_>], MetricValue) -> Result<(), E>,
    ) -> Result<(), E> {
        let [runtime, role, service] = self.process;
        let mut buf = NumBuffer::new();
        let identity = [
            ("contract_version", CONTRACT_VERSION.format_into(&mut buf)),
            ("profile_hash", self.hash),
            ("profile_id", self.id),
            runtime,
            role,
            service,
        ];
        emit(Family::ProfileInfo, &identity, MetricValue::Count(1))?;
        emit(
            Family::ProfileFileMatch,
            &self.process,
            MetricValue::Flag(self.file_match),
        )?;
        emit(
            Family::ProfileFileLastCheck,
            &self.process,
            MetricValue::Timestamp {
                millis: self.file_checked_at_epoch_ms,
            },
        )
    }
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
        let exec = &self.diagnostics.executor;
        let queue = &self.diagnostics.queue;
        let totals = &self.diagnostics.totals;
        match family {
            Family::ProfileInfo | Family::ProfileFileMatch | Family::ProfileFileLastCheck => Ok(()),
            Family::PolicyInfo => {
                let labels = [
                    (
                        "attempt_timeout_mode",
                        self.worker.executor.attempt_timeout.mode().as_str(),
                    ),
                    ("queue_age_mode", self.worker.queue.max_age.mode().as_str()),
                ];
                emit(&labels, MetricValue::Count(1))
            }
            Family::Enabled => emit(&[], MetricValue::Flag(exec.enabled)),
            Family::ConfiguredWorkers => {
                emit(&[], MetricValue::Count(exec.configured_workers as u64))
            }
            Family::RunningWorkers => exec
                .running_workers
                .map_or(Ok(()), |count| emit(&[], MetricValue::Count(count))),
            Family::AttemptTimeout => {
                self.worker
                    .executor
                    .attempt_timeout
                    .fixed()
                    .map_or(Ok(()), |timeout| {
                        emit(
                            &[],
                            MetricValue::Seconds {
                                millis: timeout.as_millis(),
                            },
                        )
                    })
            }
            Family::MaxQueueAge => self.worker.queue.max_age.fixed().map_or(Ok(()), |age| {
                emit(
                    &[],
                    MetricValue::Seconds {
                        millis: age.as_millis(),
                    },
                )
            }),
            Family::QueueBounded => emit(&[], MetricValue::Flag(queue.bounded)),
            Family::QueueCapacity => queue.capacity.map_or(Ok(()), |capacity| {
                emit(&[], MetricValue::Count(capacity as u64))
            }),
            Family::QueueDepth => queue
                .depth
                .map_or(Ok(()), |count| emit(&[], MetricValue::Count(count))),
            Family::InFlight => exec
                .in_flight
                .map_or(Ok(()), |count| emit(&[], MetricValue::Count(count))),
            Family::OldestQueuedAge => queue
                .oldest_queued_age_ms
                .map_or(Ok(()), |millis| emit(&[], MetricValue::Seconds { millis })),
            Family::OldestInFlightAge => exec
                .oldest_in_flight_age_ms
                .map_or(Ok(()), |millis| emit(&[], MetricValue::Seconds { millis })),
            Family::QueueSnapshotSuccess => emit(
                &[],
                MetricValue::Flag(queue.snapshot_status == QueueSnapshotStatus::Current),
            ),
            Family::QueueSnapshotLastSuccess => {
                queue.last_success_at_epoch_ms.map_or(Ok(()), |millis| {
                    emit(&[], MetricValue::Timestamp { millis })
                })
            }
            Family::Admissions => {
                for (result, count) in totals.admissions.entries() {
                    emit(&[("result", result.as_str())], MetricValue::Count(count))?;
                }
                Ok(())
            }
            Family::Attempts => {
                for (outcome, count) in totals.attempts.entries() {
                    emit(&[("outcome", outcome.as_str())], MetricValue::Count(count))?;
                }
                Ok(())
            }
            Family::Discarded => {
                for (reason, count) in totals.discarded.entries() {
                    emit(&[("reason", reason.as_str())], MetricValue::Count(count))?;
                }
                Ok(())
            }
        }
    }
}
