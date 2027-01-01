use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use tokio::time::{MissedTickBehavior, interval, timeout};

use super::snapshot::{
    Observation, QUEUE_SAMPLE_INTERVAL, QUEUE_SAMPLE_TIMEOUT, QueueSnapshot,
    QueueSnapshotErrorCode, QueueValues,
};
use crate::time::SampleTime;

#[derive(Debug)]
struct SampleHistory {
    latest: QueueSnapshot,
    attempted_at: Option<Instant>,
    succeeded_at: Option<Instant>,
}

impl SampleHistory {
    fn record(&mut self, at: Instant, mut observed: QueueSnapshot) -> QueueSnapshot {
        if let Observation::Unavailable {
            last_success_at_epoch_ms,
            ..
        } = &mut observed.0
        {
            *last_success_at_epoch_ms = self.latest.last_success_at_epoch_ms();
        } else if self.succeeded_at.is_none_or(|time| time <= at) {
            self.succeeded_at = Some(at);
            if let Observation::Unavailable {
                last_success_at_epoch_ms,
                ..
            } = &mut self.latest.0
            {
                *last_success_at_epoch_ms = observed.last_success_at_epoch_ms();
            }
        }
        if self.attempted_at.is_none_or(|time| time <= at) {
            self.attempted_at = Some(at);
            self.latest = observed;
        }
        observed
    }
}

#[derive(Debug)]
pub struct QueueSampler<S> {
    source: S,
    history: Mutex<SampleHistory>,
}

impl<S> QueueSampler<S> {
    pub const fn new(source: S) -> Self {
        Self {
            source,
            history: Mutex::new(SampleHistory {
                latest: QueueSnapshot::unavailable(QueueSnapshotErrorCode::NotSampled, None),
                attempted_at: None,
                succeeded_at: None,
            }),
        }
    }

    pub fn latest(&self) -> QueueSnapshot {
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
    }

    pub async fn sample<F, E>(&self, now: SampleTime) -> QueueSnapshot
    where
        S: Fn() -> F + Sync,
        F: Future<Output = Result<QueueValues, E>> + Send,
    {
        let observed = match timeout(QUEUE_SAMPLE_TIMEOUT, (self.source)()).await {
            Ok(Ok(values)) => QueueSnapshot::current(values, now),
            Ok(Err(_)) | Err(_) => QueueSnapshot::unavailable(QueueSnapshotErrorCode::Failed, None),
        };
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record(now.mono, observed)
    }

    pub async fn run<F, E>(&self)
    where
        S: Fn() -> F + Sync,
        F: Future<Output = Result<QueueValues, E>> + Send,
    {
        let mut ticks = interval(QUEUE_SAMPLE_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            self.sample(SampleTime::now()).await;
        }
    }
}
