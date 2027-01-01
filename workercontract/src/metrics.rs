mod descriptor;
mod escape;
mod samples;
mod stream;
#[cfg(test)]
mod tests;

use std::fmt;
use std::io::{self, Write};

use self::samples::{Label, ProfileObservation};
use crate::{
    diagnostics::DiagnosticsEnvelope, profile::Profile, registry::Registry, time::SampleTime,
};

use descriptor::{DESCRIPTORS, Descriptor, WORKER_FAMILIES};
pub use descriptor::{Labels, MetricFamily, MetricSample, MetricType, MetricValue};
use escape::write_escaped;
pub use escape::{escape_help, escape_label_value};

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
