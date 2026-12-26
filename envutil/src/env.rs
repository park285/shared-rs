use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::dotenv::{self, DotenvOptions};
use crate::error::Error;
use crate::secret::{self, SecretString};

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
pub struct Env {
    vars: HashMap<OsString, OsString>,
}

impl fmt::Debug for Env {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut keys: Vec<&OsStr> = self.vars.keys().map(OsString::as_os_str).collect();
        keys.sort_unstable();
        formatter
            .debug_struct("Env")
            .field("keys", &keys)
            .finish_non_exhaustive()
    }
}

impl Env {
    pub fn from_process() -> Self {
        Self::from_pairs(std::env::vars_os())
    }

    pub fn from_pairs<K, V>(pairs: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        Self {
            vars: pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    pub fn load(path: Option<&Path>, dotenv: DotenvOptions<'_>) -> Result<Self, Error> {
        let mut env = Self::from_process();
        dotenv::apply(&mut env, path, dotenv)?;
        Ok(env)
    }

    pub fn var_os(&self, key: &str) -> Option<&OsStr> {
        self.vars.get(OsStr::new(key)).map(OsString::as_os_str)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.var_os(key)
            .and_then(OsStr::to_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    pub fn require(&self, key: &str) -> Result<&str, Error> {
        self.trimmed_utf8(key)?.ok_or_else(|| Error::Missing {
            key: key.to_owned(),
        })
    }

    pub fn parse<T: FromStr>(&self, key: &str) -> Result<Option<T>, Error> {
        let Some(value) = self.trimmed_utf8(key)? else {
            return Ok(None);
        };
        value.parse::<T>().map(Some).map_err(|_| Error::Parse {
            key: key.to_owned(),
            kind: std::any::type_name::<T>(),
        })
    }

    pub fn parse_or<T: FromStr>(&self, key: &str, default: T) -> Result<T, Error> {
        Ok(self.parse(key)?.unwrap_or(default))
    }

    pub fn bool(&self, key: &str) -> Result<Option<bool>, Error> {
        let Some(value) = self.trimmed_utf8(key)? else {
            return Ok(None);
        };
        if matches_any_ignore_ascii_case(value, &["1", "true", "yes", "y", "on"]) {
            Ok(Some(true))
        } else if matches_any_ignore_ascii_case(value, &["0", "false", "no", "n", "off"]) {
            Ok(Some(false))
        } else {
            Err(Error::Parse {
                key: key.to_owned(),
                kind: "bool",
            })
        }
    }

    pub fn path(&self, key: &str) -> Option<PathBuf> {
        let raw = self.var_os(key)?;
        match raw.to_str() {
            Some(text) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
            }
            None => (!raw.is_empty()).then(|| PathBuf::from(raw)),
        }
    }

    pub fn secret(&self, key: &str) -> Result<Option<SecretString>, Error> {
        let file_key = format!("{key}_FILE");
        match (self.trimmed_utf8(key)?, self.path(&file_key)) {
            (Some(_), Some(_)) => Err(Error::Conflict {
                key: key.to_owned(),
            }),
            (Some(value), None) => Ok(Some(SecretString::new(value.to_owned()))),
            (None, Some(path)) => secret::read(&file_key, &path).map(Some),
            (None, None) => Ok(None),
        }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.vars.contains_key(OsStr::new(key))
    }

    pub(crate) fn insert(&mut self, key: &str, value: &str) {
        self.vars.insert(key.into(), value.into());
    }

    fn trimmed_utf8(&self, key: &str) -> Result<Option<&str>, Error> {
        let Some(value) = self.var_os(key) else {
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

impl dotenv::Target for Env {
    fn bool_flag(&self, key: &str) -> Result<Option<bool>, Error> {
        self.bool(key)
    }

    fn path_value(&self, key: &str) -> Option<PathBuf> {
        self.path(key)
    }

    fn contains_key(&self, key: &str) -> bool {
        self.contains(key)
    }

    fn insert_pair(&mut self, key: &str, value: &str) {
        self.insert(key, value);
    }
}

fn matches_any_ignore_ascii_case(value: &str, candidates: &[&str]) -> bool {
    candidates
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
}
