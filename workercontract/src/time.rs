use std::ops::Add;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleTime {
    pub wall: SystemTime,
    pub mono: Instant,
}

impl SampleTime {
    pub const fn new(wall: SystemTime, mono: Instant) -> Self {
        Self { wall, mono }
    }

    pub fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            mono: Instant::now(),
        }
    }

    pub fn checked_sub(self, rhs: Duration) -> Option<Self> {
        Some(Self {
            wall: self.wall.checked_sub(rhs)?,
            mono: self.mono.checked_sub(rhs)?,
        })
    }
}

impl Add<Duration> for SampleTime {
    type Output = Self;

    fn add(self, rhs: Duration) -> Self::Output {
        Self {
            wall: self.wall + rhs,
            mono: self.mono + rhs,
        }
    }
}

pub fn unix_milli(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(error) => {
            let duration = error.duration();
            let millis = duration.as_millis();
            let floored = if duration.subsec_nanos() % 1_000_000 == 0 {
                millis
            } else {
                millis.saturating_add(1)
            };
            i64::try_from(floored).map_or(i64::MIN, |value| -value)
        }
    }
}

pub fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
