use std::borrow::Cow;
use std::error::Error;
use std::fmt::{self, Write as _};

use bytes::Bytes;
use tracing::Level;
use tracing::field::{Field, Visit};

use super::Policy;
use super::json;
use super::redact::{KeyClass, REDACTED, redact_diagnostic, redact_rendered};

pub const VALUE_LIMIT: usize = 256 << 10;
pub const CORRELATION_LIMIT: usize = 1024;
pub const BLOCKED_TOO_LARGE: &str = "***BLOCKED:value_too_large***";
pub const BLOCKED_UNSUPPORTED: &str = "***BLOCKED:unsupported_type***";
pub const BLOCKED_RESOLUTION: &str = "***BLOCKED:resolution_failed***";
const ERROR_CHAIN_LIMIT: usize = 32;
pub const MESSAGE: &str = "message";
pub const RESERVED_KEYS: [&str; 4] = ["time", "level", "msg", "source"];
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

    pub fn set(&mut self, key: &str, value: &Slot) {
        if *value != Slot::Absent
            && let Some(slot) = self.slot(key)
        {
            slot.clone_from(value);
        }
    }

    fn slot(&mut self, key: &str) -> Option<&mut Slot> {
        let index = CORRELATION_KEYS.iter().position(|name| *name == key)?;
        Some(&mut self.slots[index])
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
pub struct Entry {
    pub name: &'static str,
    pub value: Vec<u8>,
    pub capture: Slot,
}

#[derive(Clone, Debug)]
enum JsonVal {
    Raw(Vec<u8>),
    Object(JsonObj),
}

impl JsonVal {
    fn estimated_bytes(&self) -> usize {
        match self {
            Self::Raw(bytes) => bytes.len(),
            Self::Object(obj) => obj.estimated_bytes() + 2,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Raw(bytes) => out.extend_from_slice(bytes),
            Self::Object(obj) => {
                out.push(b'{');
                obj.write_object_body(out);
                out.push(b'}');
            }
        }
    }
}

type JsonMember = (Cow<'static, str>, JsonVal);

#[derive(Clone, Debug, Default)]
pub struct JsonObj {
    entries: Vec<JsonMember>,
}

#[derive(Clone, Debug)]
pub struct JsonMerger {
    policy: Policy,
    obj: JsonObj,
    reserved: JsonObj,
    capture: Capture,
}

impl JsonMerger {
    pub fn new(policy: Policy, capture: Capture) -> Self {
        Self {
            policy,
            obj: JsonObj::default(),
            reserved: JsonObj::default(),
            capture,
        }
    }

    pub fn insert_entries(&mut self, entries: impl IntoIterator<Item = Entry>) {
        for entry in entries {
            self.insert_one(entry);
        }
    }

    fn insert_one(&mut self, entry: Entry) {
        if !self.policy.dotted_groups {
            if RESERVED_KEYS.contains(&entry.name) {
                self.reserved
                    .set_scalar(Cow::Borrowed(entry.name), entry.value);
            } else {
                self.capture.set(entry.name, &entry.capture);
                self.obj.set_scalar(Cow::Borrowed(entry.name), entry.value);
            }
            return;
        }
        let path = group_path(entry.name);
        if path
            .first()
            .is_some_and(|head| RESERVED_KEYS.contains(head))
        {
            self.reserved.set_path(&path, entry.value);
        } else {
            self.capture.set(entry.name, &entry.capture);
            self.obj.set_path(&path, entry.value);
        }
    }

    pub fn finish(mut self) -> (JsonObj, Capture) {
        self.obj.finish(self.reserved);
        (self.obj, self.capture)
    }
}

impl JsonObj {
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn finish(&mut self, reserved: Self) {
        if !reserved.is_empty() {
            self.attach_reserved(reserved);
        }
    }

    fn attach_reserved(&mut self, reserved: Self) {
        let mut bucket = String::from("fields");
        loop {
            let Some(index) = self.entries.iter().position(|(key, _)| **key == *bucket) else {
                self.entries
                    .push((Cow::Owned(bucket), JsonVal::Object(reserved)));
                return;
            };
            if let JsonVal::Object(existing) = &mut self.entries[index].1 {
                existing.merge_object(reserved);
                return;
            }
            bucket.insert(0, '_');
        }
    }

    fn merge_object(&mut self, other: Self) {
        for (key, value) in other.entries {
            match value {
                JsonVal::Raw(bytes) => self.set_scalar(key, bytes),
                JsonVal::Object(nested) => self.merge_nested(key, nested),
            }
        }
    }

    fn merge_nested(&mut self, key: Cow<'static, str>, nested: Self) {
        if let Some(index) = self.entries.iter().position(|(name, _)| *name == key) {
            if let JsonVal::Object(existing) = &mut self.entries[index].1 {
                existing.merge_object(nested);
            } else {
                self.entries[index].1 = JsonVal::Object(nested);
            }
        } else {
            self.entries.push((key, JsonVal::Object(nested)));
        }
    }

    fn set_scalar(&mut self, key: Cow<'static, str>, value: Vec<u8>) {
        if let Some(index) = self.entries.iter().position(|(name, _)| *name == key) {
            self.entries[index].1 = JsonVal::Raw(value);
        } else {
            self.entries.push((key, JsonVal::Raw(value)));
        }
    }

    fn set_path(&mut self, path: &[&'static str], value: Vec<u8>) {
        match path {
            [] => {}
            [leaf] => self.set_scalar(Cow::Borrowed(leaf), value),
            [head, rest @ ..] => {
                let child = self.ensure_child(head);
                child.set_path(rest, value);
            }
        }
    }

    fn ensure_child(&mut self, key: &'static str) -> &mut Self {
        let pos = if let Some(index) = self.entries.iter().position(|(name, _)| *name == key) {
            if !matches!(self.entries[index].1, JsonVal::Object(_)) {
                self.entries[index].1 = JsonVal::Object(Self::default());
            }
            index
        } else {
            self.entries
                .push((Cow::Borrowed(key), JsonVal::Object(Self::default())));
            self.entries.len() - 1
        };
        match &mut self.entries[pos].1 {
            JsonVal::Object(obj) => obj,
            JsonVal::Raw(_) => unreachable!(),
        }
    }

    pub fn estimated_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(k, v)| k.len() + v.estimated_bytes() + 4)
            .sum()
    }

    pub fn write_members(&self, out: &mut Vec<u8>) {
        for (key, value) in &self.entries {
            out.push(b',');
            json::string(out, key);
            out.push(b':');
            value.write(out);
        }
    }

    fn write_object_body(&self, out: &mut Vec<u8>) {
        for (index, (key, value)) in self.entries.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            json::string(out, key);
            out.push(b':');
            value.write(out);
        }
    }
}

pub fn group_path(key: &str) -> Vec<&str> {
    let path: Vec<&str> = key.split('.').collect();
    if path.iter().any(|segment| segment.is_empty()) {
        vec![key]
    } else {
        path
    }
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

pub fn encode_text(key: &str, value: &str, policy: Policy) -> (Vec<u8>, Slot) {
    let class = KeyClass::of(key, policy);
    if class == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    if value.len() > VALUE_LIMIT {
        return encoded_string(key, BLOCKED_TOO_LARGE);
    }
    encoded_string(key, &class.sanitize(value))
}

pub fn encode_rendered(
    key: &str,
    policy: Policy,
    render: impl FnOnce(&mut Bounded) -> fmt::Result,
) -> (Vec<u8>, Slot) {
    let class = KeyClass::of(key, policy);
    if class == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    match bounded(render) {
        Ok(text) if class.hides_rendered(&text) => encoded_string(key, REDACTED),
        Ok(text) => encoded_string(key, &redact_rendered(&text, policy)),
        Err(blocked) => encoded_string(key, blocked),
    }
}

pub fn encode_error(key: &str, error: &(dyn Error + 'static), policy: Policy) -> (Vec<u8>, Slot) {
    encode_rendered(key, policy, |text| chain(text, error))
}

pub fn encode_integer<I: itoa::Integer>(key: &str, value: I, policy: Policy) -> (Vec<u8>, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    let mut out = Vec::new();
    json::integer(&mut out, value);
    (out, Slot::Other)
}

pub fn encode_bool(key: &str, value: bool, policy: Policy) -> (Vec<u8>, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    let raw = if value {
        b"true".to_vec()
    } else {
        b"false".to_vec()
    };
    (raw, Slot::Other)
}

pub fn encode_float(key: &str, value: f64, policy: Policy) -> (Vec<u8>, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    let mut out = Vec::new();
    json::float(&mut out, value);
    (out, Slot::Other)
}

pub fn encode_bytes(key: &str, policy: Policy) -> (Vec<u8>, Slot) {
    let shown = match KeyClass::of(key, policy) {
        KeyClass::Masked => REDACTED,
        KeyClass::Broad | KeyClass::Plain => BLOCKED_UNSUPPORTED,
    };
    encoded_string(key, shown)
}

fn encoded_string(key: &str, text: &str) -> (Vec<u8>, Slot) {
    let mut out = Vec::with_capacity(text.len() + 2);
    json::string(&mut out, text);
    if !CORRELATION_KEYS.contains(&key) {
        return (out, Slot::Other);
    }
    let limited = &text[..text.floor_char_boundary(CORRELATION_LIMIT)];
    (out, Slot::Text(limited.to_owned()))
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

pub struct Visitor<'a> {
    pub entries: &'a mut Vec<Entry>,
    pub policy: Policy,
    pub message: Option<&'a mut String>,
    pub replace: bool,
}

impl Visitor<'_> {
    fn push(&mut self, field: &Field, encoded: (Vec<u8>, Slot)) {
        let name = field.name();
        let entry = Entry {
            name,
            value: encoded.0,
            capture: encoded.1,
        };
        if self.replace
            && let Some(existing) = self.entries.iter_mut().find(|item| item.name == name)
        {
            *existing = entry;
            return;
        }
        self.entries.push(entry);
    }
}

impl Visit for Visitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == MESSAGE
            && let Some(message) = self.message.as_deref_mut()
        {
            *message = bounded(|text| write!(text, "{value:?}"))
                .map_or_else(str::to_owned, |text| redact_diagnostic(&text).into_owned());
            return;
        }
        let encoded = encode_rendered(field.name(), self.policy, |text| write!(text, "{value:?}"));
        self.push(field, encoded);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == MESSAGE
            && let Some(message) = self.message.as_deref_mut()
        {
            *message = if value.len() > VALUE_LIMIT {
                BLOCKED_TOO_LARGE.to_owned()
            } else {
                redact_diagnostic(value).into_owned()
            };
            return;
        }
        let encoded = encode_text(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        let encoded = encode_error(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        let encoded = encode_integer(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        let encoded = encode_integer(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        let encoded = encode_integer(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        let encoded = encode_integer(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        let encoded = encode_float(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        let encoded = encode_bool(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_bytes(&mut self, field: &Field, _value: &[u8]) {
        let encoded = encode_bytes(field.name(), self.policy);
        self.push(field, encoded);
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
    pub fn line(&self, obj: &JsonObj) -> Bytes {
        let mut out = Vec::with_capacity(96 + self.msg.len() + obj.estimated_bytes());
        out.extend_from_slice(b"{\"time\":");
        json::string(&mut out, self.time);
        out.extend_from_slice(b",\"level\":");
        json::string(&mut out, self.level);
        if let Some(source) = self.source {
            out.extend_from_slice(b",\"source\":");
            json::string(&mut out, source);
        }
        out.extend_from_slice(b",\"msg\":");
        json::string(&mut out, self.msg);
        obj.write_members(&mut out);
        out.extend_from_slice(b"}\n");
        Bytes::from(out)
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
        "TRACE"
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
