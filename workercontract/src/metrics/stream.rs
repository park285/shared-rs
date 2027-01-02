use std::fmt;
use std::range::Range;
use std::sync::LazyLock;

use super::descriptor::{DESCRIPTORS, Descriptor, MetricValue, WORKER_FAMILIES, write_value};
use super::escape::{escape_help, write_escaped};
use super::samples::{self, Label, ProfileObservation, WorkerObservation};

static HEADERS: LazyLock<[String; DESCRIPTORS.len()]> = LazyLock::new(|| {
    DESCRIPTORS.map(|Descriptor(name, help, kind)| {
        format!(
            "# HELP {name} {}\n# TYPE {name} {}\n",
            escape_help(help),
            kind.as_str()
        )
    })
});

pub(super) fn write<'a>(
    profile: &ProfileObservation<'_>,
    observations: impl Iterator<Item = WorkerObservation<'a>>,
    out: &mut impl fmt::Write,
) -> fmt::Result {
    let headers = &*HEADERS;
    profile.samples(|family, labels, value| {
        out.write_str(&headers[family as usize])?;
        out.write_str(DESCRIPTORS[family as usize].0)?;
        out.write_char('{')?;
        write_labels(out, labels)?;
        finish_sample(out, value)
    })?;
    let mut capacity = label_bytes(&profile.process);
    let mut workers = Vec::with_capacity(observations.size_hint().0);
    for worker in observations {
        capacity += label_bytes(&worker.queue_labels()) + label_bytes(&[worker.id_label()]);
        workers.push((worker, WorkerLabels::default()));
    }
    let mut text = String::with_capacity(capacity);
    let process = append_labels(&mut text, &profile.process, true)?;
    for (worker, labels) in &mut workers {
        labels.queue = append_labels(&mut text, &worker.queue_labels(), true)?;
        labels.id = append_labels(&mut text, &[worker.id_label()], false)?;
    }
    let encoded = EncodedLabels { text, process };
    for family in WORKER_FAMILIES {
        out.write_str(&headers[family as usize])?;
        let name = DESCRIPTORS[family as usize].0;
        for (worker, labels) in &workers {
            worker.samples(family, |extra, value| {
                out.write_str(name)?;
                out.write_char('{')?;
                encoded.write(out, labels, extra)?;
                finish_sample(out, value)
            })?;
        }
    }
    Ok(())
}

fn label_bytes(labels: &[Label<'_>]) -> usize {
    labels
        .iter()
        .map(|(key, value)| key.len() + value.len() + 4)
        .sum()
}

fn append_labels(
    text: &mut String,
    labels: &[Label<'_>],
    trailing_comma: bool,
) -> Result<Range<usize>, fmt::Error> {
    let start = text.len();
    write_labels(text, labels)?;
    if trailing_comma {
        text.push(',');
    }
    Ok(Range::from(start..text.len()))
}

#[derive(Default)]
struct WorkerLabels {
    queue: Range<usize>,
    id: Range<usize>,
}

struct EncodedLabels {
    text: String,
    process: Range<usize>,
}

impl EncodedLabels {
    fn write(
        &self,
        out: &mut impl fmt::Write,
        worker: &WorkerLabels,
        extra: &[Label<'_>],
    ) -> fmt::Result {
        let split = extra.partition_point(|(name, _)| *name < samples::QUEUE_BACKEND);
        let (before_queue, after_queue) = extra.split_at(split);
        if !before_queue.is_empty() {
            write_labels(out, before_queue)?;
            out.write_char(',')?;
        }
        out.write_str(&self.text[worker.queue])?;
        if !after_queue.is_empty() {
            write_labels(out, after_queue)?;
            out.write_char(',')?;
        }
        out.write_str(&self.text[self.process])?;
        out.write_str(&self.text[worker.id])
    }
}

fn finish_sample(out: &mut impl fmt::Write, value: MetricValue) -> fmt::Result {
    out.write_str("} ")?;
    write_value(out, value)?;
    out.write_char('\n')
}

fn write_labels(out: &mut impl fmt::Write, labels: &[Label<'_>]) -> fmt::Result {
    for (index, &(name, value)) in labels.iter().enumerate() {
        if index > 0 {
            out.write_char(',')?;
        }
        out.write_str(name)?;
        out.write_str("=\"")?;
        write_escaped(value, true, |s| out.write_str(s))?;
        out.write_char('"')?;
    }
    Ok(())
}
