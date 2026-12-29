#[cfg(feature = "tokio")]
mod queue;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use serde::Serialize;

#[cfg(feature = "tokio")]
pub use queue::QueueSampler;

use crate::{SampleTime, millis, unix_milli};

pub const QUEUE_SAMPLE_INTERVAL: Duration = Duration::from_secs(15);
pub const QUEUE_SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueSnapshotStatus {
    Current,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum QueueSnapshotErrorCode {
    #[serde(rename = "not_sampled")]
    NotSampled,
    #[serde(rename = "queue_snapshot_failed")]
    Failed,
    #[serde(rename = "queue_snapshot_stale")]
    Stale,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueValues {
    pub depth: u64,
    pub oldest_queued_age: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueSnapshot(Observation);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Observation {
    Current {
        depth: u64,
        oldest_queued_age_ms: u64,
        last_success_at_epoch_ms: i64,
        last_success_mono: Instant,
    },
    Unavailable {
        last_success_at_epoch_ms: Option<i64>,
        error_code: QueueSnapshotErrorCode,
    },
}

impl QueueSnapshot {
    pub fn current(values: QueueValues, observed_at: SampleTime) -> Self {
        if values.depth == 0 && !values.oldest_queued_age.is_zero() {
            return Self::unavailable(QueueSnapshotErrorCode::Failed, None);
        }
        Self(Observation::Current {
            depth: values.depth,
            oldest_queued_age_ms: millis(values.oldest_queued_age),
            last_success_at_epoch_ms: unix_milli(observed_at.wall),
            last_success_mono: observed_at.mono,
        })
    }

    pub const fn unavailable(
        error_code: QueueSnapshotErrorCode,
        last_success_at_epoch_ms: Option<i64>,
    ) -> Self {
        Self(Observation::Unavailable {
            last_success_at_epoch_ms,
            error_code,
        })
    }

    pub const fn status(self) -> QueueSnapshotStatus {
        match self.0 {
            Observation::Current { .. } => QueueSnapshotStatus::Current,
            Observation::Unavailable { .. } => QueueSnapshotStatus::Unavailable,
        }
    }

    pub const fn depth(self) -> Option<u64> {
        match self.0 {
            Observation::Current { depth, .. } => Some(depth),
            Observation::Unavailable { .. } => None,
        }
    }

    pub const fn oldest_queued_age_ms(self) -> Option<u64> {
        match self.0 {
            Observation::Current {
                oldest_queued_age_ms,
                ..
            } => Some(oldest_queued_age_ms),
            Observation::Unavailable { .. } => None,
        }
    }

    pub const fn last_success_at_epoch_ms(self) -> Option<i64> {
        match self.0 {
            Observation::Current {
                last_success_at_epoch_ms,
                ..
            } => Some(last_success_at_epoch_ms),
            Observation::Unavailable {
                last_success_at_epoch_ms,
                ..
            } => last_success_at_epoch_ms,
        }
    }

    pub const fn error_code(self) -> Option<QueueSnapshotErrorCode> {
        match self.0 {
            Observation::Current { .. } => None,
            Observation::Unavailable { error_code, .. } => Some(error_code),
        }
    }

    pub(crate) const fn last_success_mono(self) -> Option<Instant> {
        match self.0 {
            Observation::Current {
                last_success_mono, ..
            } => Some(last_success_mono),
            Observation::Unavailable { .. } => None,
        }
    }
}
