use tracing::field::Visit;

use super::policy::Policy;
use super::record::{Entry, Visitor};

pub struct SpanFields {
    pub entries: Vec<Entry>,
    policy: Policy,
}

impl SpanFields {
    pub const fn new(policy: Policy) -> Self {
        Self {
            entries: Vec::new(),
            policy,
        }
    }

    pub fn record(&mut self, values: impl FnOnce(&mut dyn Visit)) {
        values(&mut Visitor {
            entries: &mut self.entries,
            policy: self.policy,
            message: None,
            replace: true,
        });
    }
}
