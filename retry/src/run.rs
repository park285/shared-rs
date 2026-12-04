use std::num::NonZeroU32;
use std::time::Duration;

use crate::backoff::exponential_backoff;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: NonZeroU32,
    pub base_delay: Duration,
    pub max_delay: Option<Duration>,
    pub jitter: Duration,
}

pub trait RetryHooks<E> {
    fn should_retry(&mut self, _error: &E) -> bool {
        true
    }

    fn delay(&mut self, _error: &E, _computed: Duration) -> Option<Duration> {
        None
    }

    fn on_retry(&mut self, _attempt: u32, _error: &E, _delay: Duration) {}
}

impl<E> RetryHooks<E> for () {}

impl RetryPolicy {
    fn delay<E>(&self, attempt: u32, error: &E, hooks: &mut impl RetryHooks<E>) -> Duration {
        let jitter = self
            .max_delay
            .map_or(self.jitter, |limit| self.jitter.min(limit));
        let ceiling = self.max_delay.map(|limit| limit.saturating_sub(jitter));
        let computed = exponential_backoff(attempt, self.base_delay, ceiling, jitter);
        let chosen = hooks.delay(error, computed).unwrap_or(computed);
        self.max_delay.map_or(chosen, |limit| chosen.min(limit))
    }
}

pub async fn with_retry<T, E, F, Fut>(
    policy: &RetryPolicy,
    hooks: &mut impl RetryHooks<E>,
    mut operation: F,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let attempts = policy.max_attempts.get();
    let mut failed = 0;
    loop {
        let error = match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        failed += 1;
        if failed >= attempts || !hooks.should_retry(&error) {
            return Err(error);
        }
        let delay = policy.delay(failed - 1, &error, hooks);
        hooks.on_retry(failed, &error, delay);
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
}
