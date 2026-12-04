use std::future::{Ready, ready};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::{RetryOptions, with_retry};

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
struct Notes(Mutex<Vec<Note>>);

impl Notes {
    fn record(&self, attempt: u32, error: u32, delay: Duration) {
        self.0.lock().expect("notes").push((attempt, error, delay));
    }

    fn taken(&self) -> Vec<Note> {
        self.0.lock().expect("notes").clone()
    }
}

#[tokio::test(start_paused = true)]
async fn retries_with_doubling_delays_until_success() {
    let script = Script::new(3);
    let notes = Notes::default();
    let on_retry =
        |attempt: u32, error: &u32, delay: Duration| notes.record(attempt, *error, delay);
    let options = RetryOptions {
        max_attempts: 5,
        base_delay: SECOND,
        on_retry: Some(&on_retry),
        ..RetryOptions::default()
    };
    let started = Instant::now();
    let result = with_retry(&options, || script.call()).await;
    assert_eq!(
        (result, started.elapsed(), notes.taken()),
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
    let options = RetryOptions {
        max_attempts: 3,
        base_delay: SECOND,
        ..RetryOptions::default()
    };
    let result = with_retry(&options, || script.call()).await;
    assert_eq!((result, script.calls()), (Err(3), 3));
}

#[tokio::test(start_paused = true)]
async fn zero_attempts_still_run_once() {
    let script = Script::new(0);
    let options = RetryOptions {
        max_attempts: 0,
        ..RetryOptions::default()
    };
    let result = with_retry(&options, || script.call()).await;
    assert_eq!((result, script.calls()), (Err(1), 1));
}

#[tokio::test(start_paused = true)]
async fn refused_errors_end_without_waiting() {
    let script = Script::new(0);
    let notes = Notes::default();
    let on_retry =
        |attempt: u32, error: &u32, delay: Duration| notes.record(attempt, *error, delay);
    let should_retry = |error: &u32| *error < 2;
    let options = RetryOptions {
        max_attempts: 5,
        base_delay: SECOND,
        should_retry: Some(&should_retry),
        on_retry: Some(&on_retry),
        ..RetryOptions::default()
    };
    let started = Instant::now();
    let result = with_retry(&options, || script.call()).await;
    assert_eq!(
        (result, started.elapsed(), notes.taken()),
        (Err(2), SECOND, vec![(1, 1, SECOND)])
    );
}

#[tokio::test(start_paused = true)]
async fn max_delay_caps_overrides_and_backoff() {
    let script = Script::new(4);
    let notes = Notes::default();
    let on_retry =
        |attempt: u32, error: &u32, delay: Duration| notes.record(attempt, *error, delay);
    let delay_override =
        |error: &u32, _: Duration| (*error == 1).then_some(Duration::from_secs(10));
    let options = RetryOptions {
        max_attempts: 4,
        base_delay: Duration::from_secs(2),
        max_delay: Some(Duration::from_secs(3)),
        delay_override: Some(&delay_override),
        on_retry: Some(&on_retry),
        ..RetryOptions::default()
    };
    let result = with_retry(&options, || script.call()).await;
    let three = Duration::from_secs(3);
    assert_eq!(
        (result, notes.taken()),
        (Ok(4), vec![(1, 1, three), (2, 2, three), (3, 3, three)])
    );
}

#[tokio::test(start_paused = true)]
async fn jitter_spreads_each_delay() {
    let script = Script::new(3);
    let notes = Notes::default();
    let on_retry =
        |attempt: u32, error: &u32, delay: Duration| notes.record(attempt, *error, delay);
    let jitter = Duration::from_millis(500);
    let options = RetryOptions {
        max_attempts: 3,
        base_delay: SECOND,
        jitter,
        on_retry: Some(&on_retry),
        ..RetryOptions::default()
    };
    let result = with_retry(&options, || script.call()).await;
    let delays: Vec<Duration> = notes
        .taken()
        .into_iter()
        .map(|(_, _, delay)| delay)
        .collect();
    let spread = delays.len() == 2
        && (SECOND..SECOND + jitter).contains(&delays[0])
        && (Duration::from_secs(2)..Duration::from_secs(2) + jitter).contains(&delays[1]);
    assert!(result.is_ok() && spread, "{delays:?}");
}

#[test]
fn zero_delays_retry_without_a_timer() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let script = Script::new(3);
    let options = RetryOptions {
        max_attempts: 3,
        ..RetryOptions::default()
    };
    let result = runtime.block_on(with_retry(&options, || script.call()));
    assert_eq!((result, script.calls()), (Ok(3), 3));
}
