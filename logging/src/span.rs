use std::error::Error;
use std::fmt;

use tracing::field::{Field, Visit};

use super::Policy;
use super::record::{Capture, Fields, MESSAGE, Visitor, group_path};

struct Entry {
    name: &'static str,
    value: Vec<u8>,
    capture: Capture,
}

pub struct SpanFields {
    entries: Vec<Entry>,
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
            message: None,
            replace: true,
        });
        self.merged = merged(&self.entries, policy);
    }
}

pub fn event_fields(
    policy: Policy,
    message: &mut String,
    values: impl FnOnce(&mut dyn Visit),
) -> Fields {
    let mut entries = Vec::new();
    values(&mut Keyed {
        entries: &mut entries,
        policy,
        message: Some(message),
        replace: false,
    });
    merged(&entries, policy)
}

fn merged(entries: &[Entry], policy: Policy) -> Fields {
    let mut merged = Fields::new(policy);
    for entry in ordered(entries, policy) {
        merged.put_value(entry.name, &entry.value);
        merged.capture.merge(&entry.capture);
    }
    merged
}

fn ordered(entries: &[Entry], policy: Policy) -> Vec<&Entry> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    if policy.dotted_groups {
        let paths: Vec<Vec<&str>> = entries.iter().map(|entry| group_path(entry.name)).collect();
        let first = |groups: &[&str]| {
            paths
                .iter()
                .position(|path| path.len() > groups.len() && path.starts_with(groups))
                .unwrap_or_default()
        };
        let keys: Vec<Vec<usize>> = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let groups = &path[..path.len() - 1];
                (1..=groups.len())
                    .map(|depth| first(&groups[..depth]))
                    .chain([index])
                    .collect()
            })
            .collect();
        order.sort_by(|&left, &right| keys[left].cmp(&keys[right]));
    }
    order.into_iter().map(|index| &entries[index]).collect()
}

struct Keyed<'a> {
    entries: &'a mut Vec<Entry>,
    policy: Policy,
    message: Option<&'a mut String>,
    replace: bool,
}

impl Keyed<'_> {
    fn one(&mut self, field: &Field, record: impl FnOnce(&mut Visitor<'_>)) {
        let mut fields = Fields::bare(self.policy);
        if field.name() == MESSAGE
            && let Some(message) = self.message.as_deref_mut()
        {
            record(&mut Visitor {
                fields: &mut fields,
                message: Some(message),
            });
            return;
        }
        record(&mut Visitor {
            fields: &mut fields,
            message: None,
        });
        let name = field.name();
        let entry = Entry {
            name,
            value: fields.json,
            capture: fields.capture,
        };
        let existing = self
            .entries
            .iter_mut()
            .find(|existing| self.replace && existing.name == name);
        match existing {
            Some(existing) => *existing = entry,
            None => self.entries.push(entry),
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
