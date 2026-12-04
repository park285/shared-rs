use std::collections::BTreeSet;
use std::time::Duration;

use super::{MAX_INTERVAL, exponential_backoff};

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn doubles_from_the_base_and_stops_at_the_cap() {
    let five = Some(Duration::from_secs(5));
    let cases = [
        exponential_backoff(0, SECOND, None, Duration::ZERO),
        exponential_backoff(3, SECOND, None, Duration::ZERO),
        exponential_backoff(3, SECOND, five, Duration::ZERO),
        exponential_backoff(1, Duration::from_secs(3), five, Duration::ZERO),
        exponential_backoff(0, Duration::from_secs(10), five, Duration::ZERO),
        exponential_backoff(
            1,
            Duration::from_nanos(3),
            Some(Duration::from_nanos(5)),
            Duration::ZERO,
        ),
        exponential_backoff(4, SECOND, Some(Duration::ZERO), Duration::ZERO),
    ];
    assert_eq!(
        cases,
        [
            SECOND,
            Duration::from_secs(8),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_nanos(5),
            Duration::ZERO,
        ]
    );
}

#[test]
fn a_zero_base_never_waits_even_with_jitter() {
    assert_eq!(
        exponential_backoff(5, Duration::ZERO, None, SECOND),
        Duration::ZERO
    );
}

#[test]
fn doubling_saturates_at_the_largest_go_duration() {
    let saturated = [
        exponential_backoff(200, SECOND, None, Duration::ZERO),
        exponential_backoff(u32::MAX, Duration::from_nanos(1), None, Duration::ZERO),
        exponential_backoff(0, Duration::MAX, None, Duration::ZERO),
        exponential_backoff(0, MAX_INTERVAL, None, SECOND),
    ];
    assert_eq!(saturated, [MAX_INTERVAL; 4]);
}

#[test]
fn jitter_adds_less_than_its_span() {
    let jitter = Duration::from_millis(500);
    let delays: Vec<Duration> = (0..2000)
        .map(|_| exponential_backoff(1, SECOND, None, jitter))
        .collect();
    let in_range = delays
        .iter()
        .all(|delay| (Duration::from_secs(2)..Duration::from_secs(2) + jitter).contains(delay));
    let distinct = delays.iter().collect::<BTreeSet<_>>().len();
    assert!(in_range && distinct > 1000, "{distinct}");
}
