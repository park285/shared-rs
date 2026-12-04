use std::future::{Ready, ready};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::{RetryHooks, RetryPolicy, with_retry};

const SECOND: Duration = Duration::from_secs(1);

struct Script {
    calls: AtomicU32,
    succeed_on: u32,
}

impl Script {
    const fn new(succeed_on: u32) -> Self {
        Self {
            calls: AtomicU32::new(0),
            succeed_on,
        }
    }

    fn call(&self) -> Ready<Result<u32, u32>> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        ready(if call == self.succeed_on {
            Ok(call)
        } else {
            Err(call)
        })
    }

    fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }
}

type Note = (u32, u32, Duration);

#[derive(Default)]
struct Hooks {
    asked: u32,
    notes: Vec<Note>,
    refuse_from: Option<u32>,
    override_first: Option<Duration>,
}

impl RetryHooks<u32> for Hooks {
    fn should_retry(&mut self, error: &u32) -> bool {
        self.asked += 1;
        self.refuse_from.is_none_or(|limit| *error < limit)
    }

    fn delay(&mut self, error: &u32, _computed: Duration) -> Option<Duration> {
        self.override_first.filter(|_| *error == 1)
    }

    fn on_retry(&mut self, attempt: u32, error: &u32, delay: Duration) {
        self.notes.push((attempt, *error, delay));
    }
}

fn policy(max_attempts: u32, base_delay: Duration) -> RetryPolicy {
    RetryPolicy {
        max_attempts: NonZeroU32::new(max_attempts).expect("positive attempts"),
        base_delay,
        max_delay: None,
        jitter: Duration::ZERO,
    }
}

#[tokio::test(start_paused = true)]
async fn retries_with_doubling_delays_until_success() {
    let script = Script::new(3);
    let mut hooks = Hooks::default();
    let started = Instant::now();
    let result = with_retry(&policy(5, SECOND), &mut hooks, || script.call()).await;
    assert_eq!(
        (result, started.elapsed(), hooks.notes),
        (
            Ok(3),
            Duration::from_secs(3),
            vec![(1, 1, SECOND), (2, 2, Duration::from_secs(2))]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_last_error_is_returned_after_every_attempt_fails() {
    let script = Script::new(0);
    let result = with_retry(&policy(3, SECOND), &mut (), || script.call()).await;
    assert_eq!((result, script.calls()), (Err(3), 3));
}

#[tokio::test(start_paused = true)]
async fn the_final_failure_is_not_offered_for_retry() {
    let script = Script::new(0);
    let mut hooks = Hooks::default();
    let result = with_retry(&policy(3, SECOND), &mut hooks, || script.call()).await;
    assert_eq!((result, hooks.asked), (Err(3), 2));
}

#[tokio::test(start_paused = true)]
async fn refused_errors_end_without_waiting() {
    let script = Script::new(0);
    let mut hooks = Hooks {
        refuse_from: Some(2),
        ..Hooks::default()
    };
    let started = Instant::now();
    let result = with_retry(&policy(5, SECOND), &mut hooks, || script.call()).await;
    assert_eq!(
        (result, started.elapsed(), hooks.notes),
        (Err(2), SECOND, vec![(1, 1, SECOND)])
    );
}

#[tokio::test(start_paused = true)]
async fn max_delay_caps_overrides_and_backoff() {
    let script = Script::new(4);
    let mut hooks = Hooks {
        override_first: Some(Duration::from_secs(10)),
        ..Hooks::default()
    };
    let options = RetryPolicy {
        max_delay: Some(Duration::from_secs(3)),
        ..policy(4, Duration::from_secs(2))
    };
    let result = with_retry(&options, &mut hooks, || script.call()).await;
    let three = Duration::from_secs(3);
    assert_eq!(
        (result, hooks.notes),
        (Ok(4), vec![(1, 1, three), (2, 2, three), (3, 3, three)])
    );
}

#[tokio::test(start_paused = true)]
async fn jitter_spreads_each_delay() {
    let script = Script::new(3);
    let mut hooks = Hooks::default();
    let jitter = Duration::from_millis(500);
    let options = RetryPolicy {
        jitter,
        ..policy(3, SECOND)
    };
    let result = with_retry(&options, &mut hooks, || script.call()).await;
    let delays: Vec<Duration> = hooks.notes.iter().map(|(_, _, delay)| *delay).collect();
    let spread = delays.len() == 2
        && (SECOND..SECOND + jitter).contains(&delays[0])
        && (Duration::from_secs(2)..Duration::from_secs(2) + jitter).contains(&delays[1]);
    assert!(result.is_ok() && spread, "{delays:?}");
}

#[tokio::test(start_paused = true)]
async fn jitter_survives_the_max_delay_cap() {
    let script = Script::new(0);
    let mut hooks = Hooks::default();
    let limit = Duration::from_secs(3);
    let floor = Duration::from_secs(2);
    let options = RetryPolicy {
        max_delay: Some(limit),
        jitter: SECOND,
        ..policy(8, Duration::from_secs(10))
    };
    let _ = with_retry(&options, &mut hooks, || script.call()).await;
    let delays: Vec<Duration> = hooks.notes.iter().map(|(_, _, delay)| *delay).collect();
    let spread = delays.len() == 7
        && delays.iter().all(|delay| (floor..limit).contains(delay))
        && delays.iter().any(|delay| *delay != delays[0]);
    assert!(spread, "{delays:?}");
}

#[test]
fn zero_delays_retry_without_a_timer() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let script = Script::new(3);
    let result = runtime.block_on(with_retry(&policy(3, Duration::ZERO), &mut (), || {
        script.call()
    }));
    assert_eq!((result, script.calls()), (Ok(3), 3));
}
