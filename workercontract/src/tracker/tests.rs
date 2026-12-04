use std::time::{Duration, Instant};

use super::{ExecutorSnapshot, ExecutorTracker};

#[test]
fn running_workers_never_drop_below_zero() {
    let tracker = ExecutorTracker::default();
    tracker.start_workers(3);
    let stops = [tracker.stop_workers(1), tracker.stop_workers(5)];
    assert_eq!(stops, [true, false]);
    assert_eq!(tracker.snapshot(Instant::now()).running_workers, 2);
}

#[test]
fn reports_the_oldest_attempt_still_executing() {
    let tracker = ExecutorTracker::default();
    let start = Instant::now();
    let later = start + Duration::from_millis(1_250);
    let first = tracker.begin_attempt(start);
    let second = tracker.begin_attempt(start + Duration::from_millis(400));
    let both = tracker.snapshot(later);
    let ends = [tracker.end_attempt(first), tracker.end_attempt(first)];
    let one = tracker.snapshot(later);
    let last = tracker.end_attempt(second);
    let snapshot = |in_flight, oldest_in_flight_age_ms| ExecutorSnapshot {
        running_workers: 0,
        in_flight,
        oldest_in_flight_age_ms,
    };
    assert_eq!(
        (both, ends, one, last, tracker.snapshot(later)),
        (
            snapshot(2, 1_250),
            [true, false],
            snapshot(1, 850),
            true,
            snapshot(0, 0)
        )
    );
}
