use std::fmt;
use std::sync::Arc;

use std::time::SystemTime;

#[cfg(feature = "file")]
use jiff::{Timestamp, tz::TimeZone};

use super::{json, policy::Policy};

pub trait Clock: Send + Sync + fmt::Debug + 'static {
    fn now(&self) -> SystemTime;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

impl Clock for fn() -> SystemTime {
    fn now(&self) -> SystemTime {
        self()
    }
}

#[derive(Clone, Debug)]
pub enum Zone {
    Utc,
    #[cfg(feature = "file")]
    Local(TimeZone),
}

#[derive(Clone, Debug)]
pub struct Stamp {
    pub clock: Arc<dyn Clock>,
    pub zone: Zone,
    pub policy: Policy,
}

impl Stamp {
    pub fn text(&self) -> String {
        let at = self.clock.now();
        let offset = match &self.zone {
            Zone::Utc => 0,
            #[cfg(feature = "file")]
            Zone::Local(zone) => {
                Timestamp::try_from(at).map_or(0, |at| zone.to_offset(at).seconds())
            }
        };
        json::timestamp(at, offset)
    }
}
