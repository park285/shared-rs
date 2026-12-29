use std::fmt;
use std::sync::Arc;

use std::time::SystemTime;

use jiff::tz::TimeZone;

use super::{Policy, json};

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
pub struct Stamp {
    pub clock: Arc<dyn Clock>,
    pub zone: TimeZone,
    pub policy: Policy,
}

impl Stamp {
    pub fn text(&self) -> String {
        json::timestamp(self.clock.now(), &self.zone)
    }
}
