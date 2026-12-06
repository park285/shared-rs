use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::{
    QueueSampler, QueueSnapshot, QueueSnapshotErrorCode, QueueSnapshotStatus, QueueValues,
};
use crate::tests::sample_at;

fn values(depth: u64, age_ms: u64) -> QueueValues {
    QueueValues {
        depth,
        oldest_queued_age: Duration::from_millis(age_ms),
    }
}

#[tokio::test]
async fn failure_omits_values_and_keeps_the_last_success_time() {
    let calls = AtomicUsize::new(0);
    let sampler = QueueSampler::new(|| {
        let call = calls.fetch_add(1, Ordering::SeqCst);
        async move {
            match call {
                0 => Ok(values(3, 1_500)),
                1 => Err("down"),
                _ => Ok(values(0, 5)),
            }
        }
    });
    assert_eq!(
        sampler.latest(),
        QueueSnapshot::unavailable(QueueSnapshotErrorCode::NotSampled, None)
    );
    let current = sampler.sample(sample_at(10_000)).await;
    assert_eq!(current.status(), QueueSnapshotStatus::Current);
    assert_eq!(
        (current.depth(), current.oldest_queued_age_ms()),
        (Some(3), Some(1_500))
    );
    let expected = QueueSnapshot::unavailable(QueueSnapshotErrorCode::Failed, Some(10_000));
    assert_eq!(sampler.sample(sample_at(25_000)).await, expected);
    assert_eq!(sampler.sample(sample_at(40_000)).await, expected);
    assert_eq!(sampler.latest(), expected);
}

#[tokio::test(start_paused = true)]
async fn source_is_bounded_by_the_query_timeout() {
    let sampler = QueueSampler::new(|| async {
        sleep(Duration::from_secs(3)).await;
        Ok::<_, ()>(values(1, 1))
    });
    let started = Instant::now();
    let snapshot = sampler.sample(sample_at(1)).await;
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    assert_eq!(snapshot.error_code(), Some(QueueSnapshotErrorCode::Failed));
}

#[tokio::test(start_paused = true)]
async fn run_samples_immediately_and_then_every_interval() {
    let calls = Arc::new(AtomicUsize::new(0));
    let sampler = QueueSampler::new({
        let calls = Arc::clone(&calls);
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok::<_, ()>(values(0, 0)))
        }
    });
    tokio::select! {
        () = sampler.run() => {}
        () = sleep(Duration::from_secs(31)) => {}
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(sampler.latest().status(), QueueSnapshotStatus::Current);
}

#[test]
fn empty_queue_with_an_age_is_not_current() {
    assert_eq!(
        QueueSnapshot::current(values(0, 1), sample_at(5)),
        QueueSnapshot::unavailable(QueueSnapshotErrorCode::Failed, None)
    );
    assert_eq!(
        QueueSnapshot::current(values(0, 0), sample_at(5)).last_success_at_epoch_ms(),
        Some(5)
    );
}
