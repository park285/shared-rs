use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::num::IntErrorKind;

use crate::dotenv::{self, DotenvOptions};
use crate::error::Error;
use crate::secret;

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
pub struct Env {
    vars: HashMap<OsString, OsString>,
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

    pub fn string(&self, key: &str, default: &str) -> Result<String, Error> {
        Ok(self.trimmed(key)?.unwrap_or(default).to_owned())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, Error> {
        Ok(self.trimmed(key)?.map(str::to_owned))
    }

    pub fn int(&self, key: &str, default: i64) -> Result<i64, Error> {
        let Some(value) = self.trimmed(key)? else {
            return Ok(default);
        };
        value.parse().map_err(|error: std::num::ParseIntError| {
            let cause = match error.kind() {
                IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => "value out of range",
                _ => "invalid syntax",
            };
            Error::invalid("int", key, cause)
        })
    }

    pub fn bool(&self, key: &str, default: bool) -> Result<bool, Error> {
        let Some(value) = self.trimmed(key)? else {
            return Ok(default);
        };
        match value.to_lowercase().as_str() {
            "1" | "true" | "yes" | "y" | "on" => Ok(true),
            "0" | "false" | "no" | "n" | "off" => Ok(false),
            _ => Err(Error::invalid("bool", key, "invalid syntax")),
        }
    }

    pub fn string_or_secret_file(&self, key: &str) -> Result<Option<String>, Error> {
        let file_key = format!("{key}_FILE");
        match (self.trimmed(key)?, self.trimmed(&file_key)?) {
            (Some(_), Some(_)) => Err(Error::new(format!(
                "envutil: {key} and {file_key} are both set"
            ))),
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
            .ok_or_else(|| Error::new(format!("envutil: env {key} is not valid UTF-8")))?
            .trim();
        Ok((!value.is_empty()).then_some(value))
    }
}
