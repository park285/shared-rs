use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

#[cfg(test)]
mod tests;

pub const MAX_INTERVAL: Duration = Duration::from_nanos(9_223_372_036_854_775_807);

pub fn exponential_backoff(
    attempt: u32,
    base: Duration,
    max_interval: Option<Duration>,
    jitter: Duration,
) -> Duration {
    if base.is_zero() {
        return Duration::ZERO;
    }
    let mut candidate = base.min(MAX_INTERVAL);
    for _ in 0..attempt {
        let doubled = double(candidate, max_interval);
        if doubled == candidate {
            break;
        }
        candidate = doubled;
    }
    add_jitter(cap(candidate, max_interval), jitter)
}

fn double(current: Duration, max_interval: Option<Duration>) -> Duration {
    if let Some(limit) = max_interval
        && current > limit / 2
    {
        return limit;
    }
    if current > MAX_INTERVAL / 2 {
        return MAX_INTERVAL;
    }
    current * 2
}

fn cap(candidate: Duration, max_interval: Option<Duration>) -> Duration {
    max_interval.map_or(candidate, |limit| candidate.min(limit))
}

fn add_jitter(candidate: Duration, jitter: Duration) -> Duration {
    let span = u64::try_from(jitter.min(MAX_INTERVAL).as_nanos()).unwrap_or(u64::MAX);
    if span == 0 {
        return candidate;
    }
    let offset = Duration::from_nanos(random_below(span));
    candidate.saturating_add(offset).min(MAX_INTERVAL)
}

fn random_below(bound: u64) -> u64 {
    let accepted = u64::MAX - u64::MAX % bound;
    loop {
        let value = RandomState::new().hash_one(bound);
        if value < accepted {
            return value % bound;
        }
    }
}
