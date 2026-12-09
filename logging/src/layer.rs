use std::io::Write;
use std::sync::Arc;

use crate::sync::Mutex;

use bytes::Bytes;
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::file::FileQueue;
use super::record::{
    Capture, Entry, Header, JsonMerger, JsonObj, Visitor, level_text, source_text,
};
use super::span::SpanFields;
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

    pub fn emit(&self, header: &Header<'_>, obj: &JsonObj, capture: &Capture) {
        let line: Bytes = header.line(obj);
        match &*self.lanes {
            Lanes::Console(target) => {
                let mut target = lock(target);
                target.write_all(&line).and_then(|()| target.flush()).ok();
            }
            Lanes::Split { file, stdout } => {
                file.send(line.clone());
                stdout.send(Queued::bounded(line, capture));
            }
        }
    }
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
        let mut event_entries: Vec<Entry> = Vec::new();
        event.record(&mut Visitor {
            entries: &mut event_entries,
            policy,
            message: Some(&mut message),
            replace: false,
        });
        let metadata = event.metadata();
        let time = self.stamp.text();
        let source = source_text(metadata.file(), metadata.line());
        let header = Header {
            time: &time,
            level: level_text(*metadata.level()),
            source: source.as_deref(),
            msg: &message,
        };
        let mut merger = JsonMerger::new(policy, header.capture());
        merge_scope(&ctx, event, &mut merger);
        merger.insert_entries(event_entries);
        let (obj, capture) = merger.finish();
        self.emit(&header, &obj, &capture);
    }
}

fn merge_scope<S>(ctx: &Context<'_, S>, event: &Event<'_>, merger: &mut JsonMerger)
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    let Some(scope) = ctx.event_scope(event) else {
        return;
    };
    for span in scope.from_root() {
        let ext = span.extensions();
        if let Some(fields) = ext.get::<SpanFields>() {
            merger.insert_entries(fields.entries.iter().cloned());
        }
    }
}
