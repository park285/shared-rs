use std::time::Duration;

use crate::backoff::exponential_backoff;

#[cfg(test)]
mod tests;

pub type ShouldRetry<'a, E> = dyn Fn(&E) -> bool + Sync + 'a;
pub type DelayOverride<'a, E> = dyn Fn(&E, Duration) -> Option<Duration> + Sync + 'a;
pub type OnRetry<'a, E> = dyn Fn(u32, &E, Duration) + Sync + 'a;

pub struct RetryOptions<'a, E> {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Option<Duration>,
    pub jitter: Duration,
    pub should_retry: Option<&'a ShouldRetry<'a, E>>,
    pub delay_override: Option<&'a DelayOverride<'a, E>>,
    pub on_retry: Option<&'a OnRetry<'a, E>>,
}

impl<E> Default for RetryOptions<'_, E> {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            base_delay: Duration::ZERO,
            max_delay: None,
            jitter: Duration::ZERO,
            should_retry: None,
            delay_override: None,
            on_retry: None,
        }
    }
}

impl<E> RetryOptions<'_, E> {
    fn retries(&self, error: &E) -> bool {
        self.should_retry
            .is_none_or(|should_retry| should_retry(error))
    }

    fn delay(&self, attempt: u32, error: &E) -> Duration {
        let computed = exponential_backoff(attempt, self.base_delay, None, self.jitter);
        let chosen = self
            .delay_override
            .and_then(|choose| choose(error, computed))
            .unwrap_or(computed);
        self.max_delay.map_or(chosen, |limit| chosen.min(limit))
    }
}

pub async fn with_retry<T, E, F, Fut>(
    options: &RetryOptions<'_, E>,
    mut operation: F,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let attempts = options.max_attempts.max(1);
    let mut failed = 0;
    loop {
        let error = match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        failed += 1;
        if !options.retries(&error) || failed >= attempts {
            return Err(error);
        }
        let delay = options.delay(failed - 1, &error);
        if let Some(on_retry) = options.on_retry {
            on_retry(failed, &error, delay);
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
}
