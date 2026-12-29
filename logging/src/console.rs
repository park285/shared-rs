use std::env;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::sync::Arc;

use bytes::Bytes;
use jiff::tz::TimeZone;
use tracing::Level;
use tracing_subscriber::Registry;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;

use super::layer::{JsonLayer, Lane};
use super::record::Capture;
use super::state::{Clock, Stamp, SystemClock};
use super::sync::Mutex;
use super::zone::{self, ZoneError};
use super::{Policy, Subscriber, lock};

#[cfg(test)]
mod tests;

const JOURNAL_STREAM: &str = "JOURNAL_STREAM";

pub struct ConsoleLane {
    output: Mutex<Box<dyn Write + Send>>,
    journal: bool,
}

impl ConsoleLane {
    pub fn new(output: Box<dyn Write + Send>, journal: bool) -> Self {
        Self {
            output: Mutex::new(output),
            journal,
        }
    }
}

impl std::fmt::Debug for ConsoleLane {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConsoleLane")
            .field("journal", &self.journal)
            .finish_non_exhaustive()
    }
}

impl Lane for ConsoleLane {
    fn emit(&self, level: Level, line: Bytes, _capture: &Capture) {
        let line = if self.journal {
            Bytes::from([journal_priority(level), &line].concat())
        } else {
            line
        };
        let mut output = lock(&self.output);
        output.write_all(&line).and_then(|()| output.flush()).ok();
    }
}

const fn journal_priority(level: Level) -> &'static [u8] {
    match level {
        Level::ERROR => b"<3>",
        Level::WARN => b"<4>",
        Level::INFO => b"<5>",
        Level::DEBUG => b"<6>",
        Level::TRACE => b"<7>",
    }
}

fn is_journal(announced: Option<&OsStr>, stream: impl AsFd) -> bool {
    let Some((device, inode)) = announced
        .and_then(OsStr::to_str)
        .and_then(|announced| announced.split_once(':'))
    else {
        return false;
    };
    rustix::fs::fstat(stream)
        .is_ok_and(|stat| device.parse() == Ok(stat.st_dev) && inode.parse() == Ok(stat.st_ino))
}

pub struct Console {
    filter: Targets,
    policy: Policy,
    output: Box<dyn Write + Send>,
    journal: bool,
    shows_target: bool,
    clock: Arc<dyn Clock>,
    zone: Option<TimeZone>,
}

impl std::fmt::Debug for Console {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Console")
            .field("filter", &self.filter)
            .field("policy", &self.policy)
            .field("journal", &self.journal)
            .field("shows_target", &self.shows_target)
            .field("clock", &self.clock)
            .field("zone", &self.zone)
            .finish_non_exhaustive()
    }
}

impl Console {
    pub fn stdout(filter: Targets, policy: Policy) -> Self {
        Self::writer(filter, policy, io::stdout())
    }

    pub fn stderr(filter: Targets, policy: Policy) -> Self {
        let stderr = io::stderr();
        let journal = is_journal(env::var_os(JOURNAL_STREAM).as_deref(), &stderr);
        Self {
            journal,
            ..Self::writer(filter, policy, stderr)
        }
    }

    pub fn writer(filter: Targets, policy: Policy, output: impl Write + Send + 'static) -> Self {
        Self {
            filter,
            policy,
            output: Box::new(output),
            journal: false,
            shows_target: false,
            clock: Arc::new(SystemClock),
            zone: None,
        }
    }

    #[must_use]
    pub const fn with_target(mut self) -> Self {
        self.shows_target = true;
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: impl Clock) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    #[must_use]
    pub fn time_zone(mut self, zone: TimeZone) -> Self {
        self.zone = Some(zone);
        self
    }

    pub fn build(self) -> Result<Subscriber, ZoneError> {
        let zone = match self.zone {
            Some(zone) => zone,
            None => zone::local_zone(env::var_os("TZ").as_deref())?,
        };
        Ok(Registry::default().with(JsonLayer {
            filter: self.filter,
            stamp: Stamp {
                clock: self.clock,
                zone,
                policy: self.policy,
            },
            shows_target: self.shows_target,
            lane: Arc::new(ConsoleLane::new(self.output, self.journal)),
        }))
    }
}
