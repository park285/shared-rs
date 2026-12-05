use std::error::Error;
use std::fmt::{self, Write as _};

use tracing::Level;
use tracing::field::{Field, Visit};

use super::Policy;
use super::json::{self, Dialect};
use super::redact::{KeyClass, REDACTED, redact_diagnostic, redact_rendered};

pub const VALUE_LIMIT: usize = 256 << 10;
pub const CORRELATION_LIMIT: usize = 1024;
pub const BLOCKED_TOO_LARGE: &str = "***BLOCKED:value_too_large***";
pub const BLOCKED_UNSUPPORTED: &str = "***BLOCKED:unsupported_type***";
pub const BLOCKED_RESOLUTION: &str = "***BLOCKED:resolution_failed***";
const ERROR_CHAIN_LIMIT: usize = 32;
const MESSAGE: &str = "message";
pub const CORRELATION_KEYS: [&str; 7] = [
    "time",
    "level",
    "msg",
    "event",
    "trace_id",
    "span_id",
    "request_id",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Slot {
    #[default]
    Absent,
    Text(String),
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capture {
    slots: [Slot; 7],
}

impl Capture {
    pub fn text(&mut self, key: &str, value: &str) {
        if let Some(slot) = self.slot(key) {
            *slot = Slot::Text(value[..value.floor_char_boundary(CORRELATION_LIMIT)].to_owned());
        }
    }

    fn other(&mut self, key: &str) {
        if let Some(slot) = self.slot(key) {
            *slot = Slot::Other;
        }
    }

    fn slot(&mut self, key: &str) -> Option<&mut Slot> {
        let index = CORRELATION_KEYS.iter().position(|name| *name == key)?;
        Some(&mut self.slots[index])
    }

    pub fn merge(&mut self, later: &Self) {
        for (slot, newer) in self.slots.iter_mut().zip(&later.slots) {
            if *newer != Slot::Absent {
                slot.clone_from(newer);
            }
        }
    }

    pub fn texts(&self) -> impl Iterator<Item = (&'static str, &str)> {
        CORRELATION_KEYS
            .iter()
            .zip(&self.slots)
            .filter_map(|(key, slot)| match slot {
                Slot::Text(value) => Some((*key, value.as_str())),
                Slot::Absent | Slot::Other => None,
            })
    }
}

#[derive(Clone, Debug)]
pub struct Fields {
    pub json: Vec<u8>,
    pub capture: Capture,
    groups: Vec<String>,
    bare: bool,
    pub policy: Policy,
}

pub fn group_path(key: &str) -> Vec<&str> {
    let path: Vec<&str> = key.split('.').collect();
    if path.iter().any(|segment| segment.is_empty()) {
        vec![key]
    } else {
        path
    }
}

impl Fields {
    pub fn new(policy: Policy) -> Self {
        Self {
            json: Vec::new(),
            capture: Capture::default(),
            groups: Vec::new(),
            bare: false,
            policy,
        }
    }

    pub fn bare(policy: Policy) -> Self {
        Self {
            bare: true,
            ..Self::new(policy)
        }
    }

    pub fn put_value(&mut self, key: &str, value: &[u8]) {
        self.key(key);
        self.json.extend_from_slice(value);
        self.close();
    }

    fn key(&mut self, key: &str) {
        if self.bare {
            return;
        }
        if !self.policy.dotted_groups {
            self.member(key);
            return;
        }
        let mut path = group_path(key);
        let leaf = path.pop().unwrap_or(key);
        let open = self.groups.len();
        let shared = self
            .groups
            .iter()
            .zip(&path)
            .take_while(|(group, next)| group.as_str() == **next)
            .count();
        self.json.truncate(self.json.len() - open);
        self.json.extend(std::iter::repeat_n(b'}', open - shared));
        self.groups.truncate(shared);
        for group in &path[shared..] {
            self.member(group);
            self.json.push(b'{');
            self.groups.push((*group).to_owned());
        }
        self.member(leaf);
    }

    fn member(&mut self, name: &str) {
        if self.json.last() != Some(&b'{') {
            self.json.push(b',');
        }
        json::string(&mut self.json, name, Dialect::LogRecord);
        self.json.push(b':');
    }

    fn close(&mut self) {
        self.json
            .extend(std::iter::repeat_n(b'}', self.groups.len()));
    }

    fn put_text(&mut self, key: &str, value: &str) {
        self.key(key);
        json::string(&mut self.json, value, Dialect::LogRecord);
        self.close();
        self.capture.text(key, value);
    }

    fn put_raw(&mut self, key: &str, raw: &str) {
        self.key(key);
        self.json.extend_from_slice(raw.as_bytes());
        self.close();
        self.capture.other(key);
    }

    fn put_float(&mut self, key: &str, value: f64) {
        self.key(key);
        json::float(&mut self.json, value);
        self.close();
        if value.is_finite() {
            self.capture.other(key);
        } else {
            let mut shown = Vec::new();
            json::float(&mut shown, value);
            let text = String::from_utf8_lossy(&shown[1..shown.len() - 1]).into_owned();
            self.capture.text(key, &text);
        }
    }

    pub fn text(&mut self, key: &str, value: &str) {
        let class = KeyClass::of(key, self.policy);
        if class == KeyClass::Masked {
            self.put_text(key, REDACTED);
        } else if value.len() > VALUE_LIMIT {
            self.put_text(key, BLOCKED_TOO_LARGE);
        } else {
            self.put_text(key, &class.sanitize(value));
        }
    }

    pub fn formatted(&mut self, key: &str, value: &dyn fmt::Debug) {
        let class = KeyClass::of(key, self.policy);
        if class == KeyClass::Masked {
            self.put_text(key, REDACTED);
            return;
        }
        match bounded(|text| write!(text, "{value:?}")) {
            Ok(text) if class.hides_rendered(&text) => self.put_text(key, REDACTED),
            Ok(text) => self.put_text(key, &redact_rendered(&text, self.policy)),
            Err(blocked) => self.put_text(key, blocked),
        }
    }

    pub fn error(&mut self, key: &str, error: &(dyn Error + 'static)) {
        if KeyClass::of(key, self.policy) == KeyClass::Masked {
            self.put_text(key, REDACTED);
            return;
        }
        match bounded(|text| chain(text, error)) {
            Ok(text) => self.put_text(key, &redact_diagnostic(&text)),
            Err(blocked) => self.put_text(key, blocked),
        }
    }

    pub fn number(&mut self, key: &str, value: &dyn fmt::Display) {
        if KeyClass::of(key, self.policy) == KeyClass::Masked {
            self.put_text(key, REDACTED);
        } else {
            self.put_raw(key, &value.to_string());
        }
    }

    pub fn float(&mut self, key: &str, value: f64) {
        if KeyClass::of(key, self.policy) == KeyClass::Masked {
            self.put_text(key, REDACTED);
        } else {
            self.put_float(key, value);
        }
    }

    pub fn bytes(&mut self, key: &str) {
        let shown = match KeyClass::of(key, self.policy) {
            KeyClass::Masked => REDACTED,
            KeyClass::Broad | KeyClass::Plain => BLOCKED_UNSUPPORTED,
        };
        self.put_text(key, shown);
    }
}

fn chain(text: &mut Bounded, error: &(dyn Error + 'static)) -> fmt::Result {
    write!(text, "{error}")?;
    let mut source = error.source();
    let mut depth = 0;
    while let Some(cause) = source
        && depth < ERROR_CHAIN_LIMIT
    {
        write!(text, ": {cause}")?;
        source = cause.source();
        depth += 1;
    }
    Ok(())
}

#[derive(Default)]
pub struct Bounded {
    text: String,
    overflow: bool,
}

impl fmt::Write for Bounded {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        if self.text.len() + part.len() > VALUE_LIMIT {
            self.overflow = true;
            return Err(fmt::Error);
        }
        self.text.push_str(part);
        Ok(())
    }
}

pub fn bounded(render: impl FnOnce(&mut Bounded) -> fmt::Result) -> Result<String, &'static str> {
    let mut text = Bounded::default();
    match render(&mut text) {
        Ok(()) => Ok(text.text),
        Err(fmt::Error) if text.overflow => Err(BLOCKED_TOO_LARGE),
        Err(fmt::Error) => Err(BLOCKED_RESOLUTION),
    }
}

pub struct Visitor<'a> {
    pub fields: &'a mut Fields,
    pub message: Option<&'a mut String>,
}

impl Visitor<'_> {
    fn message(&mut self, field: &Field) -> Option<&mut String> {
        if field.name() == MESSAGE {
            self.message.as_deref_mut()
        } else {
            None
        }
    }
}

impl Visit for Visitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if let Some(message) = self.message(field) {
            *message = bounded(|text| write!(text, "{value:?}"))
                .map_or_else(str::to_owned, |text| redact_diagnostic(&text).into_owned());
        } else {
            self.fields.formatted(field.name(), value);
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if let Some(message) = self.message(field) {
            *message = if value.len() > VALUE_LIMIT {
                BLOCKED_TOO_LARGE.to_owned()
            } else {
                redact_diagnostic(value).into_owned()
            };
        } else {
            self.fields.text(field.name(), value);
        }
    }

    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        self.fields.error(field.name(), value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.number(field.name(), &value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.number(field.name(), &value);
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.fields.number(field.name(), &value);
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.fields.number(field.name(), &value);
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.fields.float(field.name(), value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields.number(field.name(), &value);
    }

    fn record_bytes(&mut self, field: &Field, _value: &[u8]) {
        self.fields.bytes(field.name());
    }
}

#[derive(Debug)]
pub struct Header<'a> {
    pub time: &'a str,
    pub level: &'static str,
    pub source: Option<&'a str>,
    pub msg: &'a str,
}

impl Header<'_> {
    pub fn line(&self, parts: &[&Fields]) -> Vec<u8> {
        let extra: usize = parts.iter().map(|part| part.json.len()).sum();
        let mut out = Vec::with_capacity(96 + self.msg.len() + extra);
        out.extend_from_slice(b"{\"time\":");
        json::string(&mut out, self.time, Dialect::LogRecord);
        out.extend_from_slice(b",\"level\":");
        json::string(&mut out, self.level, Dialect::LogRecord);
        if let Some(source) = self.source {
            out.extend_from_slice(b",\"source\":");
            json::string(&mut out, source, Dialect::LogRecord);
        }
        out.extend_from_slice(b",\"msg\":");
        json::string(&mut out, self.msg, Dialect::LogRecord);
        for part in parts {
            out.extend_from_slice(&part.json);
        }
        out.extend_from_slice(b"}\n");
        out
    }

    pub fn capture(&self) -> Capture {
        let mut capture = Capture::default();
        capture.text("time", self.time);
        capture.text("level", self.level);
        capture.text("msg", self.msg);
        capture
    }
}

pub fn level_text(level: Level) -> &'static str {
    if level == Level::ERROR {
        "ERROR"
    } else if level == Level::WARN {
        "WARN"
    } else if level == Level::INFO {
        "INFO"
    } else if level == Level::DEBUG {
        "DEBUG"
    } else {
        "DEBUG-4"
    }
}

pub fn source_text(file: Option<&str>, line: Option<u32>) -> Option<String> {
    let file = file.unwrap_or_default();
    let line = line.unwrap_or_default();
    if file.is_empty() && line == 0 {
        return None;
    }
    Some(format!("{}:{line}", last_segments(file)))
}

pub fn last_segments(path: &str) -> &str {
    let Some((prefix, _)) = path.rsplit_once('/') else {
        return path;
    };
    let Some((grandparent, _)) = prefix.rsplit_once('/') else {
        return path;
    };
    &path[grandparent.len() + 1..]
}
