use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::num::IntErrorKind;

use crate::dotenv::{self, DotenvOptions};
use crate::error::{Cause, Error, ValueKind};
use crate::secret;

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
pub struct Env {
    vars: HashMap<OsString, OsString>,
}

impl fmt::Debug for Env {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Env")
            .field("vars", &self.vars.len())
            .finish_non_exhaustive()
    }
}

impl Env {
    pub fn from_process() -> Self {
        Self::from_vars(std::env::vars_os())
    }

    pub fn from_vars<K, V>(vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        Self {
            vars: vars
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    pub fn load(options: DotenvOptions<'_>) -> Result<Self, Error> {
        let mut env = Self::from_process();
        dotenv::apply(&mut env, options)?;
        Ok(env)
    }

    pub fn var_os(&self, key: &str) -> Option<OsString> {
        self.vars.get(OsStr::new(key)).cloned()
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, Error> {
        Ok(self.trimmed(key)?.map(str::to_owned))
    }

    pub fn int(&self, key: &str) -> Result<Option<i64>, Error> {
        self.integer(key, ValueKind::Int)
    }

    pub fn int64(&self, key: &str) -> Result<Option<i64>, Error> {
        self.integer(key, ValueKind::Int64)
    }

    fn integer(&self, key: &str, kind: ValueKind) -> Result<Option<i64>, Error> {
        let Some(value) = self.trimmed(key)? else {
            return Ok(None);
        };
        value
            .parse()
            .map(Some)
            .map_err(|error: std::num::ParseIntError| {
                let cause = match error.kind() {
                    IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => Cause::Range,
                    _ => Cause::Syntax,
                };
                Error::Invalid {
                    kind,
                    key: key.to_owned(),
                    cause,
                }
            })
    }

    pub fn bool(&self, key: &str) -> Result<Option<bool>, Error> {
        let Some(value) = self.trimmed(key)? else {
            return Ok(None);
        };
        match value.to_lowercase().as_str() {
            "1" | "true" | "yes" | "y" | "on" => Ok(Some(true)),
            "0" | "false" | "no" | "n" | "off" => Ok(Some(false)),
            _ => Err(Error::Invalid {
                kind: ValueKind::Bool,
                key: key.to_owned(),
                cause: Cause::Syntax,
            }),
        }
    }

    pub fn string_or_secret_file(&self, key: &str) -> Result<Option<String>, Error> {
        let file_key = format!("{key}_FILE");
        match (self.trimmed(key)?, self.trimmed(&file_key)?) {
            (Some(_), Some(_)) => Err(Error::BothSet {
                key: key.to_owned(),
            }),
            (Some(value), None) => Ok(Some(value.to_owned())),
            (None, Some(path)) => secret::read(&file_key, path).map(Some),
            (None, None) => Ok(None),
        }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.vars.contains_key(OsStr::new(key))
    }

    pub(crate) fn insert(&mut self, key: &str, value: &str) {
        self.vars.insert(key.into(), value.into());
    }

    fn trimmed(&self, key: &str) -> Result<Option<&str>, Error> {
        let Some(value) = self.vars.get(OsStr::new(key)) else {
            return Ok(None);
        };
        let value = value
            .to_str()
            .ok_or_else(|| Error::NotUtf8 {
                key: key.to_owned(),
            })?
            .trim();
        Ok((!value.is_empty()).then_some(value))
    }
}
