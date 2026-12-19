mod error;
mod read;
mod store;
mod write;

use std::sync::Arc;

pub use error::Error;
use serde::Serialize;
pub use store::SqliteStore;
use templates::{Bundle, Catalog, View};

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

    pub fn for_room<'a>(&'a self, room: &str, locale: &'a str, variant: &'a str) -> View<'a> {
        self.catalog.for_room(room, locale, variant)
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Status {
    pub stored_generation: i64,
    pub applied_generation: i64,
    pub reconcile_failures: u64,
}
