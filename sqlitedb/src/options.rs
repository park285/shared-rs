use std::time::Duration;

use tokio::sync::Semaphore;

use crate::error::Error;

#[cfg(test)]
mod tests;

const MIN_BUSY_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_BUSY_TIMEOUT: Duration = Duration::from_millis(2_147_483_647);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub read_connections: usize,
    pub connection_max_idle: Duration,
    pub busy_timeout: Duration,
    pub journal_size_limit: i64,
    pub checkpoint_interval: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            read_connections: 4,
            connection_max_idle: Duration::from_secs(30),
            busy_timeout: Duration::from_secs(5),
            journal_size_limit: 64 << 20,
            checkpoint_interval: Duration::from_secs(300),
        }
    }
}

impl Options {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        let problems: Vec<String> = [
            (self.read_connections == 0 || self.read_connections > Semaphore::MAX_PERMITS).then(|| {
                format!(
                    "read connections must be between 1 and {}: {}",
                    Semaphore::MAX_PERMITS,
                    self.read_connections
                )
            }),
            self.connection_max_idle
                .is_zero()
                .then(|| "connection max idle time must be positive".to_owned()),
            (!(MIN_BUSY_TIMEOUT..=MAX_BUSY_TIMEOUT).contains(&self.busy_timeout)).then(|| {
                format!(
                    "busy timeout must be between {MIN_BUSY_TIMEOUT:?} and {MAX_BUSY_TIMEOUT:?}: {:?}",
                    self.busy_timeout
                )
            }),
            (self.journal_size_limit <= 0).then(|| {
                format!(
                    "journal size limit must be positive: {}",
                    self.journal_size_limit
                )
            }),
            self.checkpoint_interval
                .is_zero()
                .then(|| "checkpoint interval must be positive".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::Options(problems))
        }
    }
}
