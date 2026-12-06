mod stream;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};

use crate::diagnostics::{DiagnosticsEnvelope, WorkerDiagnostics};
use crate::profile::WorkerProfile;
use crate::registry::{RUNTIME, Registry};
use crate::sampler::QueueSnapshotStatus;
use crate::{CONTRACT_VERSION, SampleTime};

pub type Labels = BTreeMap<&'static str, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricType {
    Gauge,
    Counter,
}

impl MetricType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gauge => "gauge",
            Self::Counter => "counter",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricValue {
    Flag(bool),
    Count(u64),
    Seconds { millis: u64 },
    Timestamp { millis: i64 },
}

fn write_seconds(out: &mut impl fmt::Write, millis: u64) -> fmt::Result {
    let mut buf = itoa::Buffer::new();
    out.write_str(buf.format(millis / 1000))?;
    let fraction = millis % 1000;
    if fraction == 0 {
        return Ok(());
    }
    out.write_char('.')?;
    let (digits, trimmed) = match (fraction % 100, fraction % 10) {
        (0, _) => (1, fraction / 100),
        (_, 0) => (2, fraction / 10),
        _ => (3, fraction),
    };
    if digits == 3 && trimmed < 100 {
        out.write_char('0')?;
    }
    if digits >= 2 && trimmed < 10 {
        out.write_char('0')?;
    }
    out.write_str(buf.format(trimmed))
}

fn write_timestamp(out: &mut impl fmt::Write, millis: i64) -> fmt::Result {
    if millis < 0 {
        out.write_char('-')?;
    }
    write_seconds(out, millis.unsigned_abs())
}

pub fn write_value(out: &mut impl fmt::Write, value: MetricValue) -> fmt::Result {
    let mut buf = itoa::Buffer::new();
    match value {
        MetricValue::Flag(flag) => out.write_str(if flag { "1" } else { "0" }),
        MetricValue::Count(count) => out.write_str(buf.format(count)),
        MetricValue::Seconds { millis } => write_seconds(out, millis),
        MetricValue::Timestamp { millis } => write_timestamp(out, millis),
    }
}

impl fmt::Display for MetricValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_value(formatter, *self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricSample {
    pub labels: Labels,
    pub value: MetricValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricFamily {
    pub name: &'static str,
    pub help: &'static str,
    pub kind: MetricType,
    pub samples: Vec<MetricSample>,
}

#[derive(Clone, Copy)]
pub enum Family {
    ProfileInfo,
    ProfileFileMatch,
    ProfileFileLastCheck,
    PolicyInfo,
    Enabled,
    ConfiguredWorkers,
    RunningWorkers,
    AttemptTimeout,
    MaxQueueAge,
    QueueBounded,
    QueueCapacity,
    QueueDepth,
    InFlight,
    OldestQueuedAge,
    OldestInFlightAge,
    QueueSnapshotSuccess,
    QueueSnapshotLastSuccess,
    Admissions,
    Attempts,
    Discarded,
}

pub const WORKER_FAMILIES: [Family; 17] = [
    Family::PolicyInfo,
    Family::Enabled,
    Family::ConfiguredWorkers,
    Family::RunningWorkers,
    Family::AttemptTimeout,
    Family::MaxQueueAge,
    Family::QueueBounded,
    Family::QueueCapacity,
    Family::QueueDepth,
    Family::InFlight,
    Family::OldestQueuedAge,
    Family::OldestInFlightAge,
    Family::QueueSnapshotSuccess,
    Family::QueueSnapshotLastSuccess,
    Family::Admissions,
    Family::Attempts,
    Family::Discarded,
];

pub struct Descriptor(pub &'static str, pub &'static str, pub MetricType);

pub const DESCRIPTORS: [Descriptor; 20] = [
    Descriptor(
        "iris_stack_worker_profile_info",
        "Loaded stack worker profile identity.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_profile_file_match",
        "Whether current profile file bytes match the loaded profile.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_profile_file_last_check_timestamp_seconds",
        "Unix timestamp of the last profile file comparison.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_policy_info",
        "Configured attempt timeout and queue age policy modes.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_enabled",
        "Whether the worker executor is enabled by the profile.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_configured_workers",
        "Configured executor concurrency for this process.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_running_workers",
        "Currently running executor workers in this process.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_attempt_timeout_seconds",
        "Fixed attempt timeout in seconds.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_max_queue_age_seconds",
        "Fixed maximum queue age in seconds.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_queue_bounded",
        "Whether the canonical queue has a bounded capacity.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_queue_capacity",
        "Bounded canonical queue capacity in items.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_queue_depth",
        "Current ready canonical queue depth.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_in_flight",
        "Attempts currently executing in this process.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_oldest_queued_age_seconds",
        "Age of the oldest ready queue item in seconds.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_oldest_in_flight_age_seconds",
        "Age of the oldest executing attempt in seconds.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_queue_snapshot_success",
        "Whether the latest canonical queue snapshot succeeded.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_queue_snapshot_last_success_timestamp_seconds",
        "Unix timestamp of the last successful canonical queue snapshot.",
        MetricType::Gauge,
    ),
    Descriptor(
        "iris_stack_worker_admissions_total",
        "Canonical queue admissions by ownership result.",
        MetricType::Counter,
    ),
    Descriptor(
        "iris_stack_worker_attempts_total",
        "Started worker attempts by terminal outcome.",
        MetricType::Counter,
    ),
    Descriptor(
        "iris_stack_worker_discarded_total",
        "Owned work discarded before attempt start by reason.",
        MetricType::Counter,
    ),
];

struct Families([MetricFamily; 20]);

impl Families {
    fn new() -> Self {
        Self(
            DESCRIPTORS.map(|Descriptor(name, help, kind)| MetricFamily {
                name,
                help,
                kind,
                samples: Vec::new(),
            }),
        )
    }

    fn add(&mut self, family: Family, labels: Labels, value: MetricValue) {
        self.0[family as usize]
            .samples
            .push(MetricSample { labels, value });
    }
}

impl Registry {
    pub fn metrics(&self, observed_at: SampleTime) -> Vec<MetricFamily> {
        let envelope = self.diagnostics(observed_at);
        let mut families = Families::new();
        profile_samples(&mut families, &envelope);
        for (id, worker, _) in self.workers() {
            if let Some(diagnostics) = envelope.workers.get(id) {
                let labels = worker_labels(&envelope, id, diagnostics);
                worker_samples(&mut families, &labels, worker, diagnostics);
            }
        }
        families.0.into()
    }

    pub fn write_prometheus(
        &self,
        out: &mut impl fmt::Write,
        observed_at: SampleTime,
    ) -> fmt::Result {
        stream::write_registry_prometheus(self, out, observed_at)
    }
}

fn profile_samples(families: &mut Families, envelope: &DiagnosticsEnvelope) {
    let process = Labels::from([
        ("stack_service", envelope.service.clone()),
        ("stack_role", envelope.role.clone()),
        ("runtime", RUNTIME.to_owned()),
    ]);
    let mut identity = process.clone();
    identity.extend([
        ("contract_version", CONTRACT_VERSION.to_string()),
        ("profile_id", envelope.profile.id.clone()),
        ("profile_hash", envelope.profile.hash.clone()),
    ]);
    families.add(Family::ProfileInfo, identity, MetricValue::Count(1));
    families.add(
        Family::ProfileFileMatch,
        process.clone(),
        MetricValue::Flag(envelope.profile.file_match),
    );
    families.add(
        Family::ProfileFileLastCheck,
        process,
        MetricValue::Timestamp {
            millis: envelope.profile.file_checked_at_epoch_ms,
        },
    );
}

fn worker_labels(
    envelope: &DiagnosticsEnvelope,
    id: &str,
    diagnostics: &WorkerDiagnostics,
) -> Labels {
    Labels::from([
        ("stack_service", envelope.service.clone()),
        ("stack_role", envelope.role.clone()),
        ("worker", id.to_owned()),
        ("runtime", diagnostics.runtime.to_owned()),
        (
            "queue_backend",
            diagnostics.queue.backend.as_str().to_owned(),
        ),
        ("queue_scope", diagnostics.queue.scope.as_str().to_owned()),
    ])
}

fn worker_samples(
    families: &mut Families,
    labels: &Labels,
    worker: &WorkerProfile,
    diagnostics: &WorkerDiagnostics,
) {
    let mut policy = labels.clone();
    policy.extend([
        (
            "attempt_timeout_mode",
            worker.executor.attempt_timeout.mode().as_str().to_owned(),
        ),
        (
            "queue_age_mode",
            worker.queue.max_age.mode().as_str().to_owned(),
        ),
    ]);
    families.add(Family::PolicyInfo, policy, MetricValue::Count(1));
    families.add(
        Family::Enabled,
        labels.clone(),
        MetricValue::Flag(diagnostics.executor.enabled),
    );
    families.add(
        Family::ConfiguredWorkers,
        labels.clone(),
        MetricValue::Count(diagnostics.executor.configured_workers as u64),
    );
    policy_samples(families, labels, worker);
    queue_samples(families, labels, diagnostics);
    executor_samples(families, labels, diagnostics);
    total_samples(families, labels, diagnostics);
}

fn policy_samples(families: &mut Families, labels: &Labels, worker: &WorkerProfile) {
    if let Some(timeout) = worker.executor.attempt_timeout.fixed() {
        families.add(
            Family::AttemptTimeout,
            labels.clone(),
            MetricValue::Seconds {
                millis: timeout.as_millis(),
            },
        );
    }
    if let Some(max_age) = worker.queue.max_age.fixed() {
        families.add(
            Family::MaxQueueAge,
            labels.clone(),
            MetricValue::Seconds {
                millis: max_age.as_millis(),
            },
        );
    }
}

fn queue_samples(families: &mut Families, labels: &Labels, diagnostics: &WorkerDiagnostics) {
    let queue = &diagnostics.queue;
    families.add(
        Family::QueueBounded,
        labels.clone(),
        MetricValue::Flag(queue.bounded),
    );
    if let Some(capacity) = queue.capacity {
        families.add(
            Family::QueueCapacity,
            labels.clone(),
            MetricValue::Count(capacity as u64),
        );
    }
    if let Some((depth, age)) = queue.depth.zip(queue.oldest_queued_age_ms) {
        families.add(
            Family::QueueDepth,
            labels.clone(),
            MetricValue::Count(depth),
        );
        families.add(
            Family::OldestQueuedAge,
            labels.clone(),
            MetricValue::Seconds { millis: age },
        );
    }
    families.add(
        Family::QueueSnapshotSuccess,
        labels.clone(),
        MetricValue::Flag(queue.snapshot_status == QueueSnapshotStatus::Current),
    );
    if let Some(millis) = queue.last_success_at_epoch_ms {
        families.add(
            Family::QueueSnapshotLastSuccess,
            labels.clone(),
            MetricValue::Timestamp { millis },
        );
    }
}

fn executor_samples(families: &mut Families, labels: &Labels, diagnostics: &WorkerDiagnostics) {
    let executor = &diagnostics.executor;
    let (Some(running), Some(in_flight), Some(oldest)) = (
        executor.running_workers,
        executor.in_flight,
        executor.oldest_in_flight_age_ms,
    ) else {
        return;
    };
    families.add(
        Family::RunningWorkers,
        labels.clone(),
        MetricValue::Count(running),
    );
    families.add(
        Family::InFlight,
        labels.clone(),
        MetricValue::Count(in_flight),
    );
    families.add(
        Family::OldestInFlightAge,
        labels.clone(),
        MetricValue::Seconds { millis: oldest },
    );
}

fn total_samples(families: &mut Families, labels: &Labels, diagnostics: &WorkerDiagnostics) {
    let totals = &diagnostics.totals;
    let labelled = |name: &'static str, value: &str| {
        let mut labels = labels.clone();
        labels.insert(name, value.to_owned());
        labels
    };
    for (result, count) in totals.admissions.entries() {
        families.add(
            Family::Admissions,
            labelled("result", result.as_str()),
            MetricValue::Count(count),
        );
    }
    for (outcome, count) in totals.attempts.entries() {
        families.add(
            Family::Attempts,
            labelled("outcome", outcome.as_str()),
            MetricValue::Count(count),
        );
    }
    for (reason, count) in totals.discarded.entries() {
        families.add(
            Family::Discarded,
            labelled("reason", reason.as_str()),
            MetricValue::Count(count),
        );
    }
}

pub fn write_prometheus(writer: &mut impl Write, families: &[MetricFamily]) -> io::Result<()> {
    for family in families {
        write!(writer, "# HELP {} ", family.name)?;
        writer.write_all(escape_help(family.help).as_bytes())?;
        writeln!(writer, "\n# TYPE {} {}", family.name, family.kind.as_str())?;
        for sample in &family.samples {
            writer.write_all(family.name.as_bytes())?;
            write_labels(writer, &sample.labels)?;
            writeln!(writer, " {}", sample.value)?;
        }
    }
    Ok(())
}

fn write_labels(writer: &mut impl Write, labels: &Labels) -> io::Result<()> {
    let mut separator = '{';
    for (name, value) in labels {
        write!(writer, "{separator}{name}=\"")?;
        writer.write_all(escape_label_value(value).as_bytes())?;
        writer.write_all(b"\"")?;
        separator = ',';
    }
    if labels.is_empty() {
        Ok(())
    } else {
        writer.write_all(b"}")
    }
}

pub fn escape_help(text: &str) -> Cow<'_, str> {
    escape(text, false)
}

pub fn escape_label_value(text: &str) -> Cow<'_, str> {
    escape(text, true)
}

fn escape(text: &str, quote: bool) -> Cow<'_, str> {
    let special = |ch: char| ch == '\\' || ch == '\n' || (quote && ch == '"');
    let Some(first) = text.find(special) else {
        return Cow::Borrowed(text);
    };
    let mut escaped = String::with_capacity(text.len() + 8);
    escaped.push_str(&text[..first]);
    for ch in text[first..].chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '"' if quote => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    Cow::Owned(escaped)
}
