use std::borrow::Cow;
use std::error::Error;
use std::fmt::{self, NumBuffer, Write as _};

use bytes::Bytes;
use tracing::Level;
use tracing::field::{Field, Visit};

use super::Policy;
use super::json;
use super::redact::{KeyClass, REDACTED, redact_diagnostic, redact_message, redact_rendered};

pub const VALUE_LIMIT: usize = 256 << 10;
pub const CORRELATION_LIMIT: usize = 1024;
pub const BLOCKED_TOO_LARGE: &str = "***BLOCKED:value_too_large***";
pub const BLOCKED_UNSUPPORTED: &str = "***BLOCKED:unsupported_type***";
pub const BLOCKED_RESOLUTION: &str = "***BLOCKED:resolution_failed***";
const ERROR_CHAIN_LIMIT: usize = 32;
pub const MESSAGE: &str = "message";
pub const RESERVED_KEYS: [&str; 4] = ["time", "level", "msg", "source"];
const TARGET: &str = "target";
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

    fn set(&mut self, key: &str, value: Slot) {
        if value != Slot::Absent
            && let Some(slot) = self.slot(key)
        {
            *slot = value;
        }
    }

    fn slot(&mut self, key: &str) -> Option<&mut Slot> {
        let index = CORRELATION_KEYS.iter().position(|name| *name == key)?;
        Some(&mut self.slots[index])
    }

    #[cfg(feature = "file")]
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
pub enum Scalar {
    Raw(Bytes),
    Int(i128),
    Uint(u128),
    Float(f64),
    Bool(bool),
}

impl Scalar {
    const fn estimated_bytes(&self) -> usize {
        match self {
            Self::Raw(bytes) => bytes.len(),
            Self::Int(_) | Self::Uint(_) => 20,
            Self::Float(_) => 24,
            Self::Bool(_) => 5,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Raw(bytes) => out.extend_from_slice(bytes),
            Self::Int(value) => {
                out.extend_from_slice(value.format_into(&mut NumBuffer::new()).as_bytes());
            }
            Self::Uint(value) => {
                out.extend_from_slice(value.format_into(&mut NumBuffer::new()).as_bytes());
            }
            Self::Float(value) => {
                if value.is_finite() {
                    out.extend_from_slice(ryu::Buffer::new().format_finite(*value).as_bytes());
                } else {
                    out.extend_from_slice(b"null");
                }
            }
            Self::Bool(value) => out.extend_from_slice(if *value { b"true" } else { b"false" }),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: &'static str,
    pub value: Scalar,
    pub capture: Slot,
}

#[derive(Clone, Debug)]
enum JsonVal {
    Scalar(Scalar),
    Object(JsonObj),
}

impl JsonVal {
    fn estimated_bytes(&self) -> usize {
        match self {
            Self::Scalar(scalar) => scalar.estimated_bytes(),
            Self::Object(obj) => obj.estimated_bytes() + 2,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Scalar(scalar) => scalar.write(out),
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
    reserves_target: bool,
    capture: Capture,
}

impl JsonMerger {
    pub fn new(policy: Policy, capture: Capture) -> Self {
        Self {
            policy,
            obj: JsonObj::default(),
            reserved: JsonObj::default(),
            reserves_target: false,
            capture,
        }
    }

    pub const fn reserve_target(&mut self, reserves: bool) {
        self.reserves_target = reserves;
    }

    pub fn insert_entries(&mut self, entries: impl IntoIterator<Item = Entry>) {
        for entry in entries {
            let (mut name, tail) = field_path(entry.name, self.policy.dotted_groups);
            let reserved =
                RESERVED_KEYS.contains(&name) || (self.reserves_target && name == TARGET);
            let mut target = if reserved {
                &mut self.reserved
            } else {
                self.capture.set(entry.name, entry.capture);
                &mut self.obj
            };
            if let Some(tail) = tail {
                for segment in tail.split('.') {
                    target = target.ensure_child(name);
                    name = segment;
                }
            }
            target.set_scalar(Cow::Borrowed(name), entry.value);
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
        if reserved.is_empty() {
            return;
        }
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
            let Some((_, existing)) = self.entries.iter_mut().find(|(name, _)| *name == key) else {
                self.entries.push((key, value));
                continue;
            };
            match (existing, value) {
                (JsonVal::Object(target), JsonVal::Object(nested)) => target.merge_object(nested),
                (target, value) => *target = value,
            }
        }
    }

    fn set_scalar(&mut self, key: Cow<'static, str>, value: Scalar) {
        if let Some(index) = self.entries.iter().position(|(name, _)| *name == key) {
            self.entries[index].1 = JsonVal::Scalar(value);
        } else {
            self.entries.push((key, JsonVal::Scalar(value)));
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
            JsonVal::Scalar(_) => unreachable!(),
        }
    }

    pub fn estimated_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(k, v)| k.len() + v.estimated_bytes() + 4)
            .sum()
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

fn field_path(key: &str, grouped: bool) -> (&str, Option<&str>) {
    if grouped
        && let Some((head, tail)) = key.split_once('.')
        && !head.is_empty()
        && !tail.split('.').any(str::is_empty)
    {
        (head, Some(tail))
    } else {
        (key, None)
    }
}

#[derive(Default)]
pub struct Bounded {
    text: String,
    overflow: bool,
}

impl fmt::Write for Bounded {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        if self.overflow || part.len() > VALUE_LIMIT - self.text.len() {
            self.overflow = true;
            return Err(fmt::Error);
        }
        self.text.push_str(part);
        Ok(())
    }
}

pub fn bounded(render: impl FnOnce(&mut Bounded) -> fmt::Result) -> Result<String, &'static str> {
    let mut text = Bounded::default();
    match (render(&mut text), text.overflow) {
        (_, true) => Err(BLOCKED_TOO_LARGE),
        (Err(fmt::Error), false) => Err(BLOCKED_RESOLUTION),
        (Ok(()), false) => Ok(text.text),
    }
}

pub fn encode_text(key: &str, value: &str, policy: Policy) -> (Scalar, Slot) {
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
) -> (Scalar, Slot) {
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

pub fn encode_error(key: &str, error: &(dyn Error + 'static), policy: Policy) -> (Scalar, Slot) {
    encode_rendered(key, policy, |text| chain(text, error))
}

pub fn encode_signed(key: &str, value: i128, policy: Policy) -> (Scalar, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    (Scalar::Int(value), Slot::Other)
}

pub fn encode_unsigned(key: &str, value: u128, policy: Policy) -> (Scalar, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    (Scalar::Uint(value), Slot::Other)
}

pub fn encode_bool(key: &str, value: bool, policy: Policy) -> (Scalar, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    (Scalar::Bool(value), Slot::Other)
}

pub fn encode_float(key: &str, value: f64, policy: Policy) -> (Scalar, Slot) {
    if KeyClass::of(key, policy) == KeyClass::Masked {
        return encoded_string(key, REDACTED);
    }
    (Scalar::Float(value), Slot::Other)
}

pub fn encode_bytes(key: &str, policy: Policy) -> (Scalar, Slot) {
    let shown = match KeyClass::of(key, policy) {
        KeyClass::Masked => REDACTED,
        KeyClass::Broad | KeyClass::Plain => BLOCKED_UNSUPPORTED,
    };
    encoded_string(key, shown)
}

fn encoded_string(key: &str, text: &str) -> (Scalar, Slot) {
    let mut out = Vec::with_capacity(text.len() + 2);
    json::string(&mut out, text);
    let out = Scalar::Raw(Bytes::from(out));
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
    fn push(&mut self, field: &Field, encoded: (Scalar, Slot)) {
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
                .map_or_else(str::to_owned, redact_message);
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
        let encoded = encode_signed(field.name(), i128::from(value), self.policy);
        self.push(field, encoded);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        let encoded = encode_unsigned(field.name(), u128::from(value), self.policy);
        self.push(field, encoded);
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        let encoded = encode_signed(field.name(), value, self.policy);
        self.push(field, encoded);
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        let encoded = encode_unsigned(field.name(), value, self.policy);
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
    pub target: Option<&'a str>,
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
        if let Some(target) = self.target {
            out.extend_from_slice(b",\"target\":");
            json::string(&mut out, target);
        }
        out.extend_from_slice(b",\"msg\":");
        json::string(&mut out, self.msg);
        if !obj.is_empty() {
            out.push(b',');
            obj.write_object_body(&mut out);
        }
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
