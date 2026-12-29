use tracing_subscriber::filter::{LevelFilter, Targets};

const MAX_FILTER_BYTES: usize = 4096;
const MAX_DIRECTIVES: usize = 64;

fn parse_level(raw: &str) -> Option<LevelFilter> {
    match raw {
        "off" => Some(LevelFilter::OFF),
        "error" => Some(LevelFilter::ERROR),
        "warn" => Some(LevelFilter::WARN),
        "info" => Some(LevelFilter::INFO),
        "debug" => Some(LevelFilter::DEBUG),
        "trace" => Some(LevelFilter::TRACE),
        _ => None,
    }
}

fn trim_ows(raw: &str) -> &str {
    raw.trim_matches([' ', '\t'])
}

fn valid_target(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FilterError {
    #[error("invalid RUST_LOG: filter exceeds {MAX_FILTER_BYTES} bytes")]
    TooLong,
    #[error("invalid RUST_LOG: filter exceeds {MAX_DIRECTIVES} directives")]
    TooMany,
    #[error("invalid RUST_LOG: empty directive")]
    Empty,
    #[error("invalid RUST_LOG: duplicate default directive")]
    DuplicateDefault,
    #[error("invalid RUST_LOG: default directive must be a level")]
    DefaultLevel,
    #[error("invalid RUST_LOG: directive contains multiple equals signs")]
    MultipleEquals,
    #[error("invalid RUST_LOG: target contains an invalid character")]
    Target,
    #[error("invalid RUST_LOG: duplicate target directive")]
    DuplicateTarget,
    #[error("invalid RUST_LOG: invalid directive level")]
    Level,
}

pub fn rust_log_filter(raw: Option<&str>) -> Result<Option<Targets>, FilterError> {
    raw.filter(|raw| !raw.trim().is_empty())
        .map(parse_filter)
        .transpose()
}

fn parse_filter(raw: &str) -> Result<Targets, FilterError> {
    if raw.len() > MAX_FILTER_BYTES {
        return Err(FilterError::TooLong);
    }
    if raw.split(',').count() > MAX_DIRECTIVES {
        return Err(FilterError::TooMany);
    }
    let mut filter = Targets::new();
    let mut default_seen = false;
    let mut targets = Vec::new();
    for directive in raw.split(',').map(trim_ows) {
        if directive.is_empty() {
            return Err(FilterError::Empty);
        }
        let Some((target, level)) = directive.split_once('=') else {
            if std::mem::replace(&mut default_seen, true) {
                return Err(FilterError::DuplicateDefault);
            }
            let level = parse_level(directive).ok_or(FilterError::DefaultLevel)?;
            filter = filter.with_default(level);
            continue;
        };
        let target = trim_ows(target);
        if level.contains('=') {
            return Err(FilterError::MultipleEquals);
        }
        if !valid_target(target) {
            return Err(FilterError::Target);
        }
        if targets.contains(&target) {
            return Err(FilterError::DuplicateTarget);
        }
        let level = parse_level(trim_ows(level)).ok_or(FilterError::Level)?;
        targets.push(target);
        filter = filter.with_target(target, level);
    }
    Ok(filter)
}

#[cfg(test)]
mod tests;
