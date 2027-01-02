use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::Error;
use super::key::{Key, Scope};

pub trait Message: Serialize {
    const KEY: &'static str;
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

    pub(super) fn allows(&self, name: &str) -> bool {
        self.required.contains(name) || self.optional.contains(name)
    }
}

pub fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains('\0')
}
