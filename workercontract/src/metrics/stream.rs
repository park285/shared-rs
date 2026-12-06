use std::fmt;

use crate::diagnostics::{QueueDiagnostics, WorkerDiagnostics};
use crate::profile::{Profile, WorkerProfile};
use crate::registry::{RUNTIME, Registry, worker_diagnostics};
use crate::sampler::QueueSnapshotStatus;
use crate::{CONTRACT_VERSION, ProfileFileStatus, SampleTime};

use super::{DESCRIPTORS, Descriptor, Family, MetricValue, WORKER_FAMILIES, write_value};

struct WorkerObservation<'a> {
    id: &'a str,
    worker: &'a WorkerProfile,
    diagnostics: WorkerDiagnostics,
}

struct Stream<'a, W> {
    out: &'a mut W,
    profile: &'a Profile,
}

#[derive(Clone, Copy)]
struct CounterSample<'a> {
    family: &'a str,
    key: &'a str,
    value: &'a str,
    count: u64,
}

pub fn write_registry_prometheus(
    registry: &Registry,
    out: &mut impl fmt::Write,
    observed_at: SampleTime,
) -> fmt::Result {
    let profile = registry.loaded().profile();
    let mut stream = Stream { out, profile };
    stream.write_profile_families(registry.loaded().hash(), registry.file_status())?;
    let workers: Vec<WorkerObservation<'_>> = registry
        .workers()
        .map(|(id, worker, registration)| WorkerObservation {
            id,
            worker,
            diagnostics: worker_diagnostics(worker, registration, observed_at),
        })
        .collect();
    for family in WORKER_FAMILIES {
        stream.write_worker_family(family, &workers)?;
    }
    Ok(())
}

impl<W: fmt::Write> Stream<'_, W> {
    fn write_profile_families(&mut self, hash: &str, file: ProfileFileStatus) -> fmt::Result {
        let mut buf = itoa::Buffer::new();
        let version = buf.format(CONTRACT_VERSION);
        write_family_header(self.out, Family::ProfileInfo)?;
        self.out
            .write_str(DESCRIPTORS[Family::ProfileInfo as usize].0)?;
        write_label(self.out, true, "contract_version", version)?;
        write_label(self.out, false, "profile_hash", hash)?;
        write_label(self.out, false, "profile_id", &self.profile.profile_id)?;
        write_process_labels(self.out, self.profile, false)?;
        self.out.write_str("} 1\n")?;
        self.write_process_metric(Family::ProfileFileMatch, MetricValue::Flag(file.matches))?;
        self.write_process_metric(
            Family::ProfileFileLastCheck,
            MetricValue::Timestamp {
                millis: file.checked_at_epoch_ms,
            },
        )
    }

    fn write_process_metric(&mut self, family: Family, value: MetricValue) -> fmt::Result {
        write_family_header(self.out, family)?;
        self.out.write_str(DESCRIPTORS[family as usize].0)?;
        write_process_labels(self.out, self.profile, true)?;
        self.out.write_str("} ")?;
        write_value(self.out, value)?;
        self.out.write_char('\n')
    }

    fn write_worker_family(
        &mut self,
        family: Family,
        workers: &[WorkerObservation<'_>],
    ) -> fmt::Result {
        write_family_header(self.out, family)?;
        let name = DESCRIPTORS[family as usize].0;
        for entry in workers {
            self.write_worker_entry(family, name, entry)?;
        }
        Ok(())
    }

    fn write_worker_entry(
        &mut self,
        family: Family,
        name: &str,
        entry: &WorkerObservation<'_>,
    ) -> fmt::Result {
        match family {
            Family::PolicyInfo => self.write_policy_info_sample(name, entry),
            Family::Admissions | Family::Attempts | Family::Discarded => {
                self.write_counter_samples(family, name, entry)
            }
            _ => match scalar_worker_value(family, entry) {
                Some(value) => self.write_base_sample(name, entry, value),
                None => Ok(()),
            },
        }
    }

    fn write_base_sample(
        &mut self,
        name: &str,
        entry: &WorkerObservation<'_>,
        value: MetricValue,
    ) -> fmt::Result {
        self.out.write_str(name)?;
        write_queue_labels(self.out, &entry.diagnostics.queue, true)?;
        write_worker_identity_labels(self.out, self.profile, entry.id)?;
        self.out.write_str("} ")?;
        write_value(self.out, value)?;
        self.out.write_char('\n')
    }

    fn write_policy_info_sample(
        &mut self,
        name: &str,
        entry: &WorkerObservation<'_>,
    ) -> fmt::Result {
        self.out.write_str(name)?;
        write_label(
            self.out,
            true,
            "attempt_timeout_mode",
            entry.worker.executor.attempt_timeout.mode().as_str(),
        )?;
        write_label(
            self.out,
            false,
            "queue_age_mode",
            entry.worker.queue.max_age.mode().as_str(),
        )?;
        write_queue_labels(self.out, &entry.diagnostics.queue, false)?;
        write_worker_identity_labels(self.out, self.profile, entry.id)?;
        self.out.write_str("} 1\n")
    }

    fn write_counter_samples(
        &mut self,
        family: Family,
        name: &str,
        entry: &WorkerObservation<'_>,
    ) -> fmt::Result {
        let totals = &entry.diagnostics.totals;
        match family {
            Family::Admissions => {
                for (result, count) in totals.admissions.entries() {
                    let sample = CounterSample {
                        family: name,
                        key: "result",
                        value: result.as_str(),
                        count,
                    };
                    self.write_mid_sample(entry, sample)?;
                }
            }
            Family::Attempts => {
                for (outcome, count) in totals.attempts.entries() {
                    let sample = CounterSample {
                        family: name,
                        key: "outcome",
                        value: outcome.as_str(),
                        count,
                    };
                    self.write_front_sample(entry, sample)?;
                }
            }
            Family::Discarded => {
                for (reason, count) in totals.discarded.entries() {
                    let sample = CounterSample {
                        family: name,
                        key: "reason",
                        value: reason.as_str(),
                        count,
                    };
                    self.write_mid_sample(entry, sample)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn write_front_sample(
        &mut self,
        entry: &WorkerObservation<'_>,
        sample: CounterSample<'_>,
    ) -> fmt::Result {
        self.out.write_str(sample.family)?;
        write_label(self.out, true, sample.key, sample.value)?;
        write_queue_labels(self.out, &entry.diagnostics.queue, false)?;
        write_worker_identity_labels(self.out, self.profile, entry.id)?;
        self.out.write_str("} ")?;
        write_value(self.out, MetricValue::Count(sample.count))?;
        self.out.write_char('\n')
    }

    fn write_mid_sample(
        &mut self,
        entry: &WorkerObservation<'_>,
        sample: CounterSample<'_>,
    ) -> fmt::Result {
        self.out.write_str(sample.family)?;
        write_queue_labels(self.out, &entry.diagnostics.queue, true)?;
        write_label(self.out, false, sample.key, sample.value)?;
        write_worker_identity_labels(self.out, self.profile, entry.id)?;
        self.out.write_str("} ")?;
        write_value(self.out, MetricValue::Count(sample.count))?;
        self.out.write_char('\n')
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

fn write_family_header(out: &mut impl fmt::Write, family: Family) -> fmt::Result {
    let Descriptor(name, help, kind) = DESCRIPTORS[family as usize];
    out.write_str("# HELP ")?;
    out.write_str(name)?;
    out.write_char(' ')?;
    write_escaped(out, help, false)?;
    out.write_str("\n# TYPE ")?;
    out.write_str(name)?;
    out.write_char(' ')?;
    out.write_str(kind.as_str())?;
    out.write_char('\n')
}

fn write_process_labels(out: &mut impl fmt::Write, profile: &Profile, first: bool) -> fmt::Result {
    write_label(out, first, "runtime", RUNTIME)?;
    write_label(out, false, "stack_role", &profile.role)?;
    write_label(out, false, "stack_service", &profile.service)
}

fn write_queue_labels(
    out: &mut impl fmt::Write,
    queue: &QueueDiagnostics,
    first: bool,
) -> fmt::Result {
    write_label(out, first, "queue_backend", queue.backend.as_str())?;
    write_label(out, false, "queue_scope", queue.scope.as_str())
}

fn write_worker_identity_labels(
    out: &mut impl fmt::Write,
    profile: &Profile,
    worker_id: &str,
) -> fmt::Result {
    write_process_labels(out, profile, false)?;
    write_label(out, false, "worker", worker_id)
}

fn write_label(out: &mut impl fmt::Write, first: bool, name: &str, value: &str) -> fmt::Result {
    out.write_char(if first { '{' } else { ',' })?;
    out.write_str(name)?;
    out.write_str("=\"")?;
    write_escaped(out, value, true)?;
    out.write_char('"')
}

fn write_escaped(out: &mut impl fmt::Write, text: &str, quote: bool) -> fmt::Result {
    let mut rest = text;
    while let Some(pos) = rest.find(|ch| ch == '\\' || ch == '\n' || (quote && ch == '"')) {
        out.write_str(&rest[..pos])?;
        let escaped = match rest.as_bytes()[pos] {
            b'\\' => "\\\\",
            b'\n' => "\\n",
            _ => "\\\"",
        };
        out.write_str(escaped)?;
        rest = &rest[pos + 1..];
    }
    out.write_str(rest)
}
