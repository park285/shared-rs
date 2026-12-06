use std::time::Duration;

use tokio::sync::Semaphore;

use super::Options;
use crate::Error;

#[test]
fn busy_timeout_must_fit_sqlite() {
    let verdicts = [
        Duration::from_micros(999),
        Duration::from_millis(1),
        Duration::from_millis(2_147_483_647),
        Duration::from_millis(2_147_483_648),
    ]
    .map(|busy_timeout| {
        Options {
            busy_timeout,
            ..Options::default()
        }
        .validate()
        .is_ok()
    });
    assert_eq!(verdicts, [false, true, true, false]);
}

#[test]
fn read_connections_must_stay_within_semaphore_permits() {
    let zero = Options {
        read_connections: 0,
        ..Options::default()
    };
    let max_ok = Options {
        read_connections: Semaphore::MAX_PERMITS,
        ..Options::default()
    };
    let over_max = Options {
        read_connections: Semaphore::MAX_PERMITS + 1,
        ..Options::default()
    };
    assert_eq!(
        [
            zero.validate().is_ok(),
            max_ok.validate().is_ok(),
            over_max.validate().is_ok()
        ],
        [false, true, false]
    );
}

#[test]
fn every_problem_is_reported() {
    let options = Options {
        read_connections: 0,
        connection_max_idle: Duration::ZERO,
        busy_timeout: Duration::ZERO,
        journal_size_limit: 0,
        checkpoint_interval: Duration::ZERO,
    };
    let problems = match options.validate() {
        Err(Error::Options(problems)) => problems.len(),
        _ => 0,
    };
    assert_eq!(problems, 5);
}
