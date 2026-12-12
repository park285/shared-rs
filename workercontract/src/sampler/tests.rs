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

async fn delayed(
    millis: u64,
    result: Result<QueueValues, &'static str>,
) -> Result<QueueValues, &'static str> {
    sleep(Duration::from_millis(millis)).await;
    result
}

#[tokio::test(start_paused = true)]
async fn a_late_result_cannot_replace_a_newer_success_even_if_the_wall_clock_moves_back() {
    let first = sample_at(10_000);
    let mut later = sample_at(11_000);
    later.wall = sample_at(9_000).wall;
    for old in [Ok(values(1, 150)), Err("old error")] {
        let calls = AtomicUsize::new(0);
        let sampler = QueueSampler::new(|| match calls.fetch_add(1, Ordering::SeqCst) {
            0 => delayed(1_500, old),
            _ => delayed(0, Ok(values(2, 320))),
        });
        let (early, current) = tokio::join!(biased; sampler.sample(first), sampler.sample(later));
        assert_eq!(early.depth(), old.ok().map(|value| value.depth));
        assert_eq!(current.depth(), Some(2));
        assert_eq!(current.last_success_at_epoch_ms(), Some(9_000));
        assert_eq!(sampler.latest(), current);
    }
}

#[tokio::test(start_paused = true)]
async fn a_newer_failure_keeps_only_the_last_success_time_when_a_late_success_arrives() {
    let calls = AtomicUsize::new(0);
    let sampler = QueueSampler::new(|| match calls.fetch_add(1, Ordering::SeqCst) {
        0 => delayed(1_500, Ok(values(3, 1))),
        1 => delayed(800, Ok(values(3, 1))),
        2 => delayed(0, Err("down")),
        _ => delayed(0, Ok(values(4, 100))),
    });
    tokio::join!(
        biased;
        sampler.sample(sample_at(1)),
        sampler.sample(sample_at(2)),
        sampler.sample(sample_at(3))
    );
    assert_eq!(
        sampler.latest(),
        QueueSnapshot::unavailable(QueueSnapshotErrorCode::Failed, Some(2))
    );
    assert_eq!(sampler.sample(sample_at(4)).await.depth(), Some(4));
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_sample_does_not_reserve_a_timestamp_or_block_the_next_sample() {
    let calls = AtomicUsize::new(0);
    let sampler = QueueSampler::new(|| match calls.fetch_add(1, Ordering::SeqCst) {
        0 => delayed(1_000, Err("cancelled")),
        _ => delayed(0, Ok(values(5, 10))),
    });
    tokio::select! {
        biased;
        _ = sampler.sample(sample_at(20)) => panic!("cancelled sample completed"),
        () = sleep(Duration::from_millis(20)) => {}
    }
    assert_eq!(
        sampler.latest().error_code(),
        Some(QueueSnapshotErrorCode::NotSampled)
    );
    let next = sampler.sample(sample_at(21)).await;
    assert_eq!(next.depth(), Some(5));
    assert_eq!(sampler.latest(), next);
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
