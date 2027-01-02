use std::collections::BTreeSet;

use thiserror::Error;

use super::key::Key;

pub type Parsed<T> = Result<(T, BTreeSet<String>), Problem>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid or empty template contract")]
    Contract,
    #[error("invalid bundle metadata or incompatible contract")]
    Bundle,
    #[error("template {key:?}: {problem}")]
    Template {
        key: Key,
        #[source]
        problem: Problem,
    },
    #[error("could not serialize message arguments")]
    Arguments(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum Problem {
    #[error("invalid key, variable declaration, limits or samples")]
    InvalidSpec,
    #[error("key not in contract")]
    UnknownKey,
    #[error("missing base text")]
    MissingBase,
    #[error("duplicate key or scope")]
    Duplicate,
    #[error("channel overrides must cover all declared variants for this name and locale")]
    ChannelVariants,
    #[error("empty room or channel identifier, or invalid body")]
    InvalidEntry,
    #[error("invalid placeholder syntax")]
    Syntax,
    #[error("undeclared variable {0}")]
    Unknown(String),
    #[error("required variable {0} is not referenced")]
    Omitted(String),
    #[error("missing or invalid argument {0}")]
    Argument(String),
    #[error("size limit exceeded")]
    TooLong,
    #[cfg(feature = "minijinja")]
    #[error("MiniJinja error: {0}")]
    Jinja(#[from] minijinja::Error),
}
