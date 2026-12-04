#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::profile::{LoadedProfile, WorkerProfile};
use crate::{Error, exact};

#[derive(Debug)]
pub struct Settings<'a> {
    workers: &'a BTreeMap<String, WorkerProfile>,
    decoded: BTreeSet<&'a str>,
}

impl Settings<'_> {
    pub fn decode<T: DeserializeOwned + Serialize>(&mut self, worker_id: &str) -> Result<T, Error> {
        let failure = |problem: &str| {
            Error::new(format!(
                "workercontract: decode {worker_id} settings: {problem}"
            ))
        };
        let (id, worker) = self
            .workers
            .get_key_value(worker_id)
            .ok_or_else(|| failure("worker is missing"))?;
        if !self.decoded.insert(id.as_str()) {
            return Err(failure("worker was already decoded"));
        }
        exact::decode(worker.settings(), "settings").map_err(|problem| failure(&problem))
    }
}

impl LoadedProfile {
    pub fn decode_settings<R>(
        &self,
        decode: impl FnOnce(&mut Settings<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut settings = Settings {
            workers: &self.profile().workers,
            decoded: BTreeSet::new(),
        };
        let decoded = decode(&mut settings)?;
        let missing: Vec<&str> = self
            .profile()
            .workers
            .keys()
            .map(String::as_str)
            .filter(|id| !settings.decoded.contains(id))
            .collect();
        if !missing.is_empty() {
            return Err(Error::new(format!(
                "workercontract: worker settings: decoder worker set must match profile; missing {missing:?}"
            )));
        }
        Ok(decoded)
    }
}
