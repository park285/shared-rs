use std::sync::Arc;

use templates::{Bundle, Catalog, RenderRequest, View};

#[derive(Debug)]
pub struct Snapshot {
    pub generation: i64,
    pub(super) catalog: Arc<Catalog>,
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
