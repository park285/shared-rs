use std::collections::BTreeMap;
use std::num::{NonZeroU64, NonZeroUsize};
use std::time::Duration;

use jsonv::RawJson;

#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub service: &'a str,
    pub role: &'a str,
    pub worker_ids: &'a [&'a str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("duration must be greater than zero")]
pub struct ZeroDurationError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PositiveDuration(Duration);

impl PositiveDuration {
    pub const fn new(duration: Duration) -> Option<Self> {
        if duration.is_zero() {
            None
        } else {
            Some(Self(duration))
        }
    }

    pub const fn from_millis(ms: u64) -> Option<Self> {
        if ms == 0 {
            None
        } else {
            Some(Self(Duration::from_millis(ms)))
        }
    }

    pub const fn from_nonzero_millis(ms: NonZeroU64) -> Self {
        Self(Duration::from_millis(ms.get()))
    }

    pub const fn as_duration(self) -> Duration {
        self.0
    }

    pub fn as_millis(self) -> u64 {
        crate::time::millis(self.0)
    }
}

impl TryFrom<Duration> for PositiveDuration {
    type Error = ZeroDurationError;

    fn try_from(value: Duration) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(ZeroDurationError)
    }
}

impl From<PositiveDuration> for Duration {
    fn from(value: PositiveDuration) -> Self {
        value.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurationMode {
    Fixed,
    PerJob,
    None,
}

impl DurationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::PerJob => "per_job",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptTimeout {
    Fixed(PositiveDuration),
    PerJob,
}

impl AttemptTimeout {
    pub const fn mode(self) -> DurationMode {
        match self {
            Self::Fixed(_) => DurationMode::Fixed,
            Self::PerJob => DurationMode::PerJob,
        }
    }

    pub const fn fixed(self) -> Option<PositiveDuration> {
        match self {
            Self::Fixed(duration) => Some(duration),
            Self::PerJob => None,
        }
    }

    pub const fn fixed_duration(self) -> Option<Duration> {
        match self {
            Self::Fixed(duration) => Some(duration.as_duration()),
            Self::PerJob => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMaxAge {
    Fixed(PositiveDuration),
    PerJob,
    None,
}

impl QueueMaxAge {
    pub const fn mode(self) -> DurationMode {
        match self {
            Self::Fixed(_) => DurationMode::Fixed,
            Self::PerJob => DurationMode::PerJob,
            Self::None => DurationMode::None,
        }
    }

    pub const fn fixed(self) -> Option<PositiveDuration> {
        match self {
            Self::Fixed(duration) => Some(duration),
            Self::PerJob | Self::None => None,
        }
    }

    pub const fn fixed_duration(self) -> Option<Duration> {
        match self {
            Self::Fixed(duration) => Some(duration.as_duration()),
            Self::PerJob | Self::None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapacityMode {
    Bounded,
    Unbounded,
}

impl CapacityMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bounded => "bounded",
            Self::Unbounded => "unbounded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueCapacity {
    Bounded(NonZeroUsize),
    Unbounded,
}

impl QueueCapacity {
    pub const fn mode(self) -> CapacityMode {
        match self {
            Self::Bounded(_) => CapacityMode::Bounded,
            Self::Unbounded => CapacityMode::Unbounded,
        }
    }

    pub const fn bound(self) -> Option<NonZeroUsize> {
        match self {
            Self::Bounded(items) => Some(items),
            Self::Unbounded => None,
        }
    }

    pub const fn items(self) -> Option<usize> {
        match self {
            Self::Bounded(items) => Some(items.get()),
            Self::Unbounded => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutorProfile {
    pub enabled: bool,
    pub configured_workers: usize,
    pub attempt_timeout: AttemptTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueProfile {
    pub capacity: QueueCapacity,
    pub max_age: QueueMaxAge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerProfile {
    pub executor: ExecutorProfile,
    pub queue: QueueProfile,
    pub(super) settings: RawJson,
}

impl WorkerProfile {
    pub const fn raw_settings(&self) -> &RawJson {
        &self.settings
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub service: String,
    pub role: String,
    pub profile_id: String,
    pub workers: BTreeMap<String, WorkerProfile>,
}
