use std::io::Write;
use std::sync::{Arc, Mutex};

use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::file::FileQueue;
use super::record::{Capture, Fields, Header, Visitor, grouped, level_text, source_text};
use super::span::{SpanFields, event_fields};
use super::stdout::{Queued, StdoutLane};
use super::{Stamp, lock};

pub enum Lanes {
    Console(Mutex<Box<dyn Write + Send>>),
    Split {
        file: Arc<FileQueue>,
        stdout: Arc<StdoutLane>,
    },
}

impl std::fmt::Debug for Lanes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Console(_) => formatter.debug_tuple("Console").finish_non_exhaustive(),
            Self::Split { file, stdout } => formatter
                .debug_struct("Split")
                .field("file", file)
                .field("stdout", stdout)
                .finish(),
        }
    }
}

#[derive(Debug)]
pub struct JsonLayer {
    pub max: Level,
    pub stamp: Stamp,
    pub lanes: Arc<Lanes>,
}

impl JsonLayer {
    pub fn emits(&self, level: Level) -> bool {
        level <= self.max
    }

    pub fn emit(&self, header: &Header<'_>, parts: &[&Fields]) {
        let line = header.line(parts);
        match &*self.lanes {
            Lanes::Console(target) => {
                let mut target = lock(target);
                target.write_all(&line).and_then(|()| target.flush()).ok();
            }
            Lanes::Split { file, stdout } => {
                file.send(line.clone());
                stdout.send(Queued::bounded(line, || captured(header, parts)));
            }
        }
    }
}

fn captured(header: &Header<'_>, parts: &[&Fields]) -> Capture {
    let mut capture = header.capture();
    for part in parts {
        capture.merge(&part.capture);
    }
    capture
}

impl<S> Layer<S> for JsonLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        self.emits(*metadata.level())
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::from_level(self.max))
    }

    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut fields = SpanFields::new(self.stamp.policy);
        fields.record(|visit| attrs.record(visit));
        span.extensions_mut().insert(fields);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        if let Some(fields) = extensions.get_mut::<SpanFields>() {
            fields.record(|visit| values.record(visit));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let policy = self.stamp.policy;
        let mut message = String::new();
        let grouped = policy.dotted_groups
            && event
                .metadata()
                .fields()
                .iter()
                .any(|field| grouped(field.name()));
        let fields = if grouped {
            event_fields(policy, &mut message, |visit| event.record(visit))
        } else {
            let mut fields = Fields::new(policy);
            event.record(&mut Visitor {
                fields: &mut fields,
                message: Some(&mut message),
            });
            fields
        };
        let metadata = event.metadata();
        let time = self.stamp.text();
        let source = source_text(metadata.file(), metadata.line());
        let header = Header {
            time: &time,
            level: level_text(*metadata.level()),
            source: source.as_deref(),
            msg: &message,
        };
        let scope: Vec<_> = ctx
            .event_scope(event)
            .map_or_else(Vec::new, |scope| scope.from_root().collect());
        let extensions: Vec<_> = scope.iter().map(|span| span.extensions()).collect();
        let mut parts: Vec<&Fields> = extensions
            .iter()
            .filter_map(|extension| extension.get::<SpanFields>())
            .map(|span| &span.merged)
            .collect();
        parts.push(&fields);
        self.emit(&header, &parts);
    }
}
