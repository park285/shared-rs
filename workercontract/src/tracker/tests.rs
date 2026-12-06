use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use super::{ExecutorSnapshot, ExecutorTracker};

#[test]
fn running_workers_count_while_their_guards_live() {
    let tracker = ExecutorTracker::new();
    let first = tracker.start_workers(3);
    let second = tracker.start_workers(2);
    let running = || tracker.snapshot(Instant::now()).running_workers;
    let both = running();
    drop(first);
    let one = running();
    drop(second);
    assert_eq!([both, one, running()], [5, 2, 0]);
}

#[test]
fn reports_the_oldest_attempt_still_executing() {
    let tracker = ExecutorTracker::new();
    let start = Instant::now();
    let later = start + Duration::from_millis(1_250);
    let first = tracker.begin_attempt(start);
    let second = tracker.begin_attempt(start + Duration::from_millis(400));
    let both = tracker.snapshot(later);
    drop(first);
    let one = tracker.snapshot(later);
    drop(second);
    let snapshot = |in_flight, oldest_in_flight_age_ms| ExecutorSnapshot {
        running_workers: 0,
        in_flight,
        oldest_in_flight_age_ms,
    };
    assert_eq!(
        [both, one, tracker.snapshot(later)],
        [snapshot(2, 1_250), snapshot(1, 850), snapshot(0, 0)]
    );
}

#[test]
fn a_cancelled_attempt_and_worker_release_their_counts() {
    let tracker = Arc::new(ExecutorTracker::new());
    let mut work = Box::pin({
        let tracker = Arc::clone(&tracker);
        async move {
            let _workers = tracker.start_workers(1);
            let _attempt = tracker.begin_attempt(Instant::now());
            std::future::pending::<()>().await;
        }
    });
    let mut context = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut context).is_pending());
    let held = tracker.snapshot(Instant::now());
    drop(work);
    let released = tracker.snapshot(Instant::now());
    assert_eq!(
        [
            (held.running_workers, held.in_flight),
            (released.running_workers, released.in_flight)
        ],
        [(1, 1), (0, 0)]
    );
}

#[test]
fn unwinding_panic_releases_worker_and_attempt_guards() {
    let tracker = ExecutorTracker::new();
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _workers = tracker.start_workers(4);
        let _attempt = tracker.begin_attempt(Instant::now());
        assert_eq!(tracker.snapshot(Instant::now()).running_workers, 4);
        assert_eq!(tracker.snapshot(Instant::now()).in_flight, 1);
        panic!("simulated worker failure");
    }));
    assert!(panicked.is_err());
    let after = tracker.snapshot(Instant::now());
    assert_eq!((after.running_workers, after.in_flight), (0, 0));
}

#[tokio::test]
async fn aborted_task_releases_worker_and_attempt_guards() {
    let tracker = Arc::new(ExecutorTracker::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let handle = tokio::spawn({
        let tracker = Arc::clone(&tracker);
        let started = Arc::clone(&started);
        async move {
            let _workers = tracker.start_workers(2);
            let _attempt = tracker.begin_attempt(Instant::now());
            started.notify_one();
            std::future::pending::<()>().await;
        }
    });
    started.notified().await;
    let during = tracker.snapshot(Instant::now());
    assert_eq!((during.running_workers, during.in_flight), (2, 1));
    handle.abort();
    let _ = handle.await;
    let after = tracker.snapshot(Instant::now());
    assert_eq!((after.running_workers, after.in_flight), (0, 0));
}
