use std::error::Error;
use std::fmt;

use tracing::field::{Field, Visit};

use super::Policy;
use super::record::{Fields, Visitor};

pub struct SpanFields {
    entries: Vec<(&'static str, Fields)>,
    pub merged: Fields,
}

impl SpanFields {
    pub fn new(policy: Policy) -> Self {
        Self {
            entries: Vec::new(),
            merged: Fields::new(policy),
        }
    }

    pub fn record(&mut self, values: impl FnOnce(&mut dyn Visit)) {
        let policy = self.merged.policy;
        values(&mut Keyed {
            entries: &mut self.entries,
            policy,
        });
        let mut merged = Fields::new(policy);
        for (_, fields) in &self.entries {
            merged.json.extend_from_slice(&fields.json);
            merged.capture.merge(&fields.capture);
        }
        self.merged = merged;
    }
}

struct Keyed<'a> {
    entries: &'a mut Vec<(&'static str, Fields)>,
    policy: Policy,
}

impl Keyed<'_> {
    fn one(&mut self, field: &Field, record: impl FnOnce(&mut Visitor<'_>)) {
        let mut fields = Fields::new(self.policy);
        record(&mut Visitor {
            fields: &mut fields,
            message: None,
        });
        let name = field.name();
        match self.entries.iter_mut().find(|(key, _)| *key == name) {
            Some((_, existing)) => *existing = fields,
            None => self.entries.push((name, fields)),
        }
    }
}

impl Visit for Keyed<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.one(field, |visitor| visitor.record_debug(field, value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.one(field, |visitor| visitor.record_str(field, value));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        self.one(field, |visitor| visitor.record_error(field, value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.one(field, |visitor| visitor.record_i64(field, value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.one(field, |visitor| visitor.record_u64(field, value));
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.one(field, |visitor| visitor.record_i128(field, value));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.one(field, |visitor| visitor.record_u128(field, value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.one(field, |visitor| visitor.record_f64(field, value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.one(field, |visitor| visitor.record_bool(field, value));
    }

    fn record_bytes(&mut self, field: &Field, value: &[u8]) {
        self.one(field, |visitor| visitor.record_bytes(field, value));
    }
}
