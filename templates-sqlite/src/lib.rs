mod distribution;
mod error;
mod offline;
mod read;
mod reader;
mod store;
mod write;

use std::sync::Arc;

pub use distribution::SnapshotPublisher;
pub use error::Error;
pub use offline::{OfflineStore, load_publication};
pub use reader::TemplateReader;
use serde::Serialize;
pub use store::SqliteStore;
use templates::{Bundle, Catalog, RenderRequest, View};

#[derive(Clone, Debug, Serialize)]
pub struct Operation {
    pub id: String,
    pub expected_generation: i64,
    pub actor: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Publish,
    Rollback,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Publication {
    pub generation: i64,
    pub bundle_id: String,
    pub action: Action,
    pub operation_id: String,
    pub actor: String,
    pub reason: String,
    pub published_at_ms: i64,
}

#[derive(Debug)]
pub struct Snapshot {
    pub generation: i64,
    catalog: Arc<Catalog>,
}

impl Snapshot {
    pub fn bundle(&self) -> &Bundle {
        self.catalog.bundle()
    }

    pub fn for_channel<'a>(&'a self, channel: &str, locale: &'a str, variant: &'a str) -> View<'a> {
        self.catalog.for_channel(channel, locale, variant)
    }

    pub fn render_batch(
        &self,
        requests: &[RenderRequest],
    ) -> Vec<Result<String, templates::Error>> {
        self.catalog.render_batch(requests)
    }

    pub fn for_room<'a>(&'a self, room: &str, locale: &'a str, variant: &'a str) -> View<'a> {
        self.catalog.for_room(room, locale, variant)
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Status {
    pub stored_generation: i64,
    pub applied_generation: i64,
    pub reconcile_failures: u64,
    pub exported_generation: Option<i64>,
    pub export_failures: u64,
}
