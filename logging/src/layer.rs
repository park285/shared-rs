use std::fmt::Debug;
use std::sync::Arc;

use bytes::Bytes;
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::Stamp;
use super::record::{Capture, Entry, Header, JsonMerger, Visitor, level_text, source_text};
use super::span::SpanFields;

pub trait Lane: Debug + Send + Sync {
    fn emit(&self, level: Level, line: Bytes, capture: &Capture);
}

#[derive(Debug)]
pub struct JsonLayer {
    pub filter: Targets,
    pub stamp: Stamp,
    pub shows_target: bool,
    pub lane: Arc<dyn Lane>,
}

impl<S> Layer<S> for JsonLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        Layer::<S>::register_callsite(&self.filter, metadata)
    }

    fn enabled(&self, metadata: &Metadata<'_>, ctx: Context<'_, S>) -> bool {
        Layer::<S>::enabled(&self.filter, metadata, ctx)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Layer::<S>::max_level_hint(&self.filter)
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
            target: self.shows_target.then(|| metadata.target()),
            msg: &message,
        };
        let mut merger = JsonMerger::new(policy, header.capture());
        merger.reserve_target(self.shows_target);
        merge_scope(&ctx, event, &mut merger);
        merger.insert_entries(event_entries);
        let (obj, capture) = merger.finish();
        self.lane
            .emit(*metadata.level(), header.line(&obj), &capture);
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
