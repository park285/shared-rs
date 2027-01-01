#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use jsonv::Syntax;
use serde::de::DeserializeOwned;

use crate::error::{Error, SettingsProblem};
use crate::profile::{LoadedProfile, WorkerProfile};

#[derive(Debug)]
pub struct Settings<'a> {
    workers: &'a BTreeMap<String, WorkerProfile>,
    attempted: BTreeSet<&'a str>,
    decoded: BTreeSet<&'a str>,
}

impl Settings<'_> {
    pub fn decode<T: DeserializeOwned>(&mut self, worker_id: &str) -> Result<T, Error> {
        let failure = |problem| Error::Settings {
            worker: worker_id.to_owned(),
            problem,
        };
        let (id, worker) = self
            .workers
            .get_key_value(worker_id)
            .ok_or_else(|| failure(SettingsProblem::Missing))?;
        if !self.attempted.insert(id.as_str()) {
            return Err(failure(SettingsProblem::AlreadyDecoded));
        }
        let decoded = worker
            .raw_settings()
            .decode(Syntax::STRICT_EXACT)
            .map_err(|error| failure(SettingsProblem::Invalid(format!("settings: {error}"))))?;
        self.decoded.insert(id.as_str());
        Ok(decoded)
    }
}

impl LoadedProfile {
    pub fn decode_settings<R>(
        &self,
        decode: impl FnOnce(&mut Settings<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut settings = Settings {
            workers: &self.profile().workers,
            attempted: BTreeSet::new(),
            decoded: BTreeSet::new(),
        };
        let decoded = decode(&mut settings)?;
        let missing: Vec<String> = self
            .profile()
            .workers
            .keys()
            .filter(|id| !settings.decoded.contains(id.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(Error::UndecodedSettings(missing));
        }
        Ok(decoded)
    }
}
