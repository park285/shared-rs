mod catalog;
mod simple;

#[cfg(feature = "minijinja")]
mod jinja;

#[cfg(feature = "minijinja")]
pub use minijinja;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

pub use catalog::{Catalog, Contract, View};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use simple::{LegacyParam, fill_legacy};
use thiserror::Error;

type Parsed<T> = Result<(T, BTreeSet<String>), Problem>;

pub trait Message: Serialize {
    const KEY: &'static str;
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Key {
    pub name: String,
    pub locale: String,
    pub variant: String,
}

impl Key {
    pub fn new(name: &str, locale: &str, variant: &str) -> Self {
        Self {
            name: name.into(),
            locale: locale.into(),
            variant: variant.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Base,
    Global,
    Room(String),
    Channel(String),
}

#[derive(Clone, Debug)]
pub struct RenderRequest {
    pub key: Key,
    pub scope: Scope,
    pub args: Value,
}

impl RenderRequest {
    pub fn new(key: Key, scope: Scope, args: &impl Serialize) -> Result<Self, Error> {
        Ok(Self {
            key,
            scope,
            args: serde_json::to_value(args)?,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Entry {
    pub key: Key,
    pub scope: Scope,
    pub body: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Bundle {
    pub id: String,
    pub contract_id: String,
    pub defaults_ref: String,
    pub entries: Vec<Entry>,
}

impl Bundle {
    #[must_use]
    pub fn rebase(
        &self,
        id: &str,
        defaults_ref: &str,
        defaults: impl IntoIterator<Item = (Key, String)>,
    ) -> Self {
        let base = defaults.into_iter().map(|(key, body)| Entry {
            key,
            body,
            scope: Scope::Base,
        });
        let overrides = self
            .entries
            .iter()
            .filter(|entry| entry.scope != Scope::Base);
        Self {
            id: id.into(),
            contract_id: self.contract_id.clone(),
            defaults_ref: defaults_ref.into(),
            entries: base.chain(overrides.cloned()).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Simple,
    Literal,
    #[cfg(feature = "minijinja")]
    MiniJinja,
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub key: Key,
    pub engine: Engine,
    pub required: BTreeSet<String>,
    pub optional: BTreeSet<String>,
    pub samples: Vec<Value>,
    pub max_source_bytes: usize,
    pub max_output_bytes: usize,
}

impl Spec {
    pub fn simple(key: Key, required: &[&str]) -> Self {
        Self {
            key,
            engine: Engine::Simple,
            required: required.iter().copied().map(String::from).collect(),
            optional: BTreeSet::new(),
            samples: Vec::new(),
            max_source_bytes: 16 * 1024,
            max_output_bytes: 64 * 1024,
        }
    }

    fn allows(&self, name: &str) -> bool {
        self.required.contains(name) || self.optional.contains(name)
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid or empty template contract")]
    Contract,
    #[error("invalid bundle metadata or incompatible contract")]
    Bundle,
    #[error("template {key:?}: {problem}")]
    Template {
        key: Key,
        #[source]
        problem: Problem,
    },
    #[error("could not serialize message arguments")]
    Arguments(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum Problem {
    #[error("invalid key, variable declaration, limits or samples")]
    InvalidSpec,
    #[error("key not in contract")]
    UnknownKey,
    #[error("missing base text")]
    MissingBase,
    #[error("duplicate key or scope")]
    Duplicate,
    #[error("channel overrides must cover all declared variants for this name and locale")]
    ChannelVariants,
    #[error("empty room or channel identifier, or invalid body")]
    InvalidEntry,
    #[error("invalid placeholder syntax")]
    Syntax,
    #[error("undeclared variable {0}")]
    Unknown(String),
    #[error("required variable {0} is not referenced")]
    Omitted(String),
    #[error("missing or invalid argument {0}")]
    Argument(String),
    #[error("size limit exceeded")]
    TooLong,
    #[cfg(feature = "minijinja")]
    #[error("MiniJinja error: {0}")]
    Jinja(#[from] minijinja::Error),
}

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains('\0')
}
