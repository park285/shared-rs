use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Number(String);

impl Number {
    pub fn new(lexeme: impl Into<String>) -> Self {
        Self(lexeme.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_integer(&self) -> bool {
        let text = self.0.as_bytes();
        if text.is_empty() || self.0 == "-0" {
            return false;
        }
        text.iter()
            .enumerate()
            .all(|(index, byte)| byte.is_ascii_digit() || (*byte == b'-' && index == 0))
    }

    pub fn float(&self) -> f64 {
        self.0.parse::<f64>().unwrap_or(0.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    String(String),
    Number(Number),
    Int(i64),
    Uint(u64),
    Float(f64),
    Array(Vec<Self>),
    Object(Object),
}

impl Value {
    pub const fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub const fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    pub const fn as_number(&self) -> Option<&Number> {
        match self {
            Self::Number(number) => Some(number),
            _ => None,
        }
    }

    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::String(text.to_owned())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::String(text)
    }
}

impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Self::Bool(flag)
    }
}

impl From<i64> for Value {
    fn from(number: i64) -> Self {
        Self::Int(number)
    }
}

impl From<Number> for Value {
    fn from(number: Number) -> Self {
        Self::Number(number)
    }
}

impl From<Object> for Value {
    fn from(object: Object) -> Self {
        Self::Object(object)
    }
}

impl From<Vec<Self>> for Value {
    fn from(items: Vec<Self>) -> Self {
        Self::Array(items)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub name: String,
    pub value: Value,
}

impl Member {
    pub fn new(name: impl Into<String>, value: impl Into<Value>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

const LINEAR_MEMBERS: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct Object {
    members: Vec<Member>,
    positions: Option<HashMap<String, usize>>,
}

impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        self.members == other.members
    }
}

impl Object {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(members: impl IntoIterator<Item = Member>) -> Self {
        let mut object = Self::new();
        for member in members {
            object.set(member.name, member.value);
        }
        object
    }

    pub const fn len(&self) -> usize {
        self.members.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.index(name).map(|index| &self.members[index].value)
    }

    pub fn value(&self, name: &str) -> &Value {
        self.get(name).unwrap_or(&Value::Null)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.index(name).map(|index| &mut self.members[index].value)
    }

    pub fn has(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    pub fn set(&mut self, name: impl Into<String>, value: impl Into<Value>) {
        let name = name.into();
        let value = value.into();
        if let Some(index) = self.index(&name) {
            self.members[index].value = value;
            return;
        }
        let position = array_index(&name).map_or(self.members.len(), |key| {
            self.members.partition_point(|member| {
                array_index(&member.name).is_some_and(|other| other < key)
            })
        });
        self.members.insert(position, Member { name, value });
        self.reindex(position);
    }

    pub fn delete(&mut self, name: &str) {
        if let Some(index) = self.index(name) {
            self.members.remove(index);
            if let Some(positions) = self.positions.as_mut() {
                positions.remove(name);
                self.reindex(index);
            }
        }
    }

    pub fn delete_where(&mut self, mut remove: impl FnMut(&str, &Value) -> bool) {
        let before = self.members.len();
        self.members
            .retain(|member| !remove(&member.name, &member.value));
        if self.members.len() != before
            && let Some(positions) = self.positions.as_mut()
        {
            positions.clear();
            self.reindex(0);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.members
            .iter()
            .map(|member| (member.name.as_str(), &member.value))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut Value)> {
        self.members
            .iter_mut()
            .map(|member| (member.name.as_str(), &mut member.value))
    }

    pub fn names(&self) -> Vec<&str> {
        self.members
            .iter()
            .map(|member| member.name.as_str())
            .collect()
    }

    pub fn members(&self) -> &[Member] {
        &self.members
    }

    pub fn into_members(self) -> Vec<Member> {
        self.members
    }

    fn index(&self, name: &str) -> Option<usize> {
        match &self.positions {
            Some(positions) => positions.get(name).copied(),
            None => self.members.iter().position(|member| member.name == name),
        }
    }

    fn reindex(&mut self, from: usize) {
        let from = if self.positions.is_none() {
            if self.members.len() <= LINEAR_MEMBERS {
                return;
            }
            self.positions = Some(HashMap::with_capacity(self.members.len()));
            0
        } else {
            from
        };
        if let Some(positions) = self.positions.as_mut() {
            for (index, member) in self.members.iter().enumerate().skip(from) {
                positions.insert(member.name.clone(), index);
            }
        }
    }

    pub(super) fn from_parsed(members: Vec<Member>) -> Self {
        let mut object = if members
            .iter()
            .any(|member| array_index(&member.name).is_some())
        {
            let (mut indexed, named): (Vec<Member>, Vec<Member>) = members
                .into_iter()
                .partition(|member| array_index(&member.name).is_some());
            indexed.sort_by(|a, b| {
                a.name
                    .len()
                    .cmp(&b.name.len())
                    .then_with(|| a.name.cmp(&b.name))
            });
            indexed.extend(named);
            Self {
                members: indexed,
                positions: None,
            }
        } else {
            Self {
                members,
                positions: None,
            }
        };
        object.reindex(0);
        object
    }
}

const MAX_ARRAY_INDEX: u64 = u32::MAX as u64 - 1;
const MAX_ARRAY_INDEX_DIGITS: usize = 10;

fn array_index(name: &str) -> Option<u64> {
    if name.is_empty()
        || name.len() > MAX_ARRAY_INDEX_DIGITS
        || (name.len() > 1 && name.starts_with('0'))
    {
        return None;
    }
    if !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse::<u64>()
        .ok()
        .filter(|value| *value <= MAX_ARRAY_INDEX)
}

pub const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

pub fn safe_integer(value: &Value) -> Option<i64> {
    let Value::Number(number) = value else {
        return None;
    };
    if !number.is_integer() {
        return None;
    }
    number
        .as_str()
        .parse::<i64>()
        .ok()
        .filter(|parsed| (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(parsed))
}
