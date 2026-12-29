mod samples;
mod stream;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{self, NumBuffer};
use std::io::{self, Write};

use self::samples::{Label, ProfileObservation};
use crate::{DiagnosticsEnvelope, Profile, Registry, SampleTime};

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
    let mut buf = NumBuffer::new();
    out.write_str((millis / 1000).format_into(&mut buf))?;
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
    out.write_str(trimmed.format_into(&mut buf))
}

fn write_timestamp(out: &mut impl fmt::Write, millis: i64) -> fmt::Result {
    if millis < 0 {
        out.write_char('-')?;
    }
    write_seconds(out, millis.unsigned_abs())
}

pub fn write_value(out: &mut impl fmt::Write, value: MetricValue) -> fmt::Result {
    match value {
        MetricValue::Flag(flag) => out.write_str(if flag { "1" } else { "0" }),
        MetricValue::Count(count) => out.write_str(count.format_into(&mut NumBuffer::new())),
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

fn owned_labels(labels: &[Label<'_>]) -> impl Iterator<Item = (&'static str, String)> {
    labels.iter().map(|&(key, value)| (key, value.to_owned()))
}

fn append_worker(
    families: &mut [MetricFamily],
    process: &[Label<'_>],
    worker: &samples::WorkerObservation<'_>,
) {
    let base: Labels = owned_labels(&worker.queue_labels())
        .chain(owned_labels(process))
        .chain(owned_labels(&[worker.id_label()]))
        .collect();
    for family in WORKER_FAMILIES {
        let Ok(()) = worker.samples(family, |extra, value| {
            let mut labels = base.clone();
            labels.extend(owned_labels(extra));
            families[family as usize]
                .samples
                .push(MetricSample { labels, value });
            Ok::<_, !>(())
        });
    }
}

impl Registry {
    pub fn metrics(&self, observed_at: SampleTime) -> Vec<MetricFamily> {
        let mut families = DESCRIPTORS.map(|Descriptor(name, help, kind)| MetricFamily {
            name,
            help,
            kind,
            samples: Vec::new(),
        });
        let profile = ProfileObservation::from(self);
        let Ok(()) = profile.samples(|family, labels, value| {
            families[family as usize].samples.push(MetricSample {
                labels: owned_labels(labels).collect(),
                value,
            });
            Ok::<_, !>(())
        });
        for worker in samples::observe(self, observed_at) {
            append_worker(&mut families, &profile.process, &worker);
        }
        families.into()
    }

    pub fn write_prometheus(
        &self,
        out: &mut impl fmt::Write,
        observed_at: SampleTime,
    ) -> fmt::Result {
        stream::write(
            &ProfileObservation::from(self),
            samples::observe(self, observed_at),
            out,
        )
    }
}

impl DiagnosticsEnvelope {
    pub fn write_prometheus(&self, profile: &Profile, out: &mut impl fmt::Write) -> fmt::Result {
        if !self.workers.keys().eq(profile.workers.keys()) {
            return Err(fmt::Error);
        }
        stream::write(
            &ProfileObservation::from(self),
            samples::recorded(self, profile),
            out,
        )
    }
}

pub fn write_prometheus(writer: &mut impl Write, families: &[MetricFamily]) -> io::Result<()> {
    if families.is_empty() {
        return Ok(());
    }
    let mut buffered = io::BufWriter::with_capacity(8 * 1024, writer);
    let result = write_families(&mut buffered, families);
    let (writer, tail) = buffered.into_parts();
    result?;
    writer.write_all(&tail.expect("writer did not panic"))
}

fn write_families(writer: &mut impl Write, families: &[MetricFamily]) -> io::Result<()> {
    for family in families {
        write!(writer, "# HELP {} ", family.name)?;
        write_escaped(family.help, false, |s| writer.write_all(s.as_bytes()))?;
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
    if labels.is_empty() {
        return Ok(());
    }
    let mut separator = b"{";
    for (name, value) in labels {
        writer.write_all(separator)?;
        writer.write_all(name.as_bytes())?;
        writer.write_all(b"=\"")?;
        write_escaped(value, true, |s| writer.write_all(s.as_bytes()))?;
        writer.write_all(b"\"")?;
        separator = b",";
    }
    writer.write_all(b"}")
}

pub fn escape_help(text: &str) -> Cow<'_, str> {
    escape(text, false)
}

pub fn escape_label_value(text: &str) -> Cow<'_, str> {
    escape(text, true)
}

fn next_escape(text: &str, quote: bool) -> Option<(usize, &'static str)> {
    text.bytes()
        .enumerate()
        .find_map(|(index, byte)| match byte {
            b'\\' => Some((index, "\\\\")),
            b'\n' => Some((index, "\\n")),
            b'"' if quote => Some((index, "\\\"")),
            _ => None,
        })
}

fn write_escaped<E>(
    mut text: &str,
    quote: bool,
    mut write: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    while let Some((pos, replacement)) = next_escape(text, quote) {
        write(&text[..pos])?;
        write(replacement)?;
        text = &text[pos + 1..];
    }
    write(text)
}

fn escape(text: &str, quote: bool) -> Cow<'_, str> {
    let mut rest = text;
    let mut escaped = String::new();
    while let Some((pos, replacement)) = next_escape(rest, quote) {
        if escaped.is_empty() {
            escaped.reserve(text.len() + 8);
        }
        escaped.push_str(&rest[..pos]);
        escaped.push_str(replacement);
        rest = &rest[pos + 1..];
    }
    if escaped.is_empty() {
        return Cow::Borrowed(text);
    }
    escaped.push_str(rest);
    Cow::Owned(escaped)
}
