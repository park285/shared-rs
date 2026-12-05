use std::future::Future;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use super::{ExecutorSnapshot, ExecutorTracker};

#[test]
fn running_workers_count_while_their_guards_live() {
    let tracker = ExecutorTracker::default();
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
    let tracker = ExecutorTracker::default();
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
    let tracker = ExecutorTracker::default();
    let mut work = Box::pin({
        let tracker = tracker.clone();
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
