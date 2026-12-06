use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid JSON at byte offset {offset}: {reason}")]
pub struct Invalid {
    pub offset: usize,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Reason {
    #[error("invalid UTF-8")]
    Utf8,
    #[error("unexpected character or end of input")]
    Syntax,
    #[error("nesting exceeds the depth limit")]
    Depth,
    #[error("duplicate object key `{0}`")]
    DuplicateKey(String),
    #[error("unknown field `{0}`")]
    UnknownField(String),
    #[error("missing field `{0}`")]
    MissingField(&'static str),
    #[error("expected JSON object for struct")]
    ExpectedObjectForStruct,
    #[error("expected integer")]
    ExpectedInteger,
    #[error("number is not a finite float64")]
    NonFiniteNumber,
    #[error("invalid escape sequence")]
    Escape,
    #[error("control character in string")]
    Control,
    #[error("data after the top-level value")]
    Trailing,
    #[error("{0}")]
    Custom(String),
}

impl Invalid {
    pub(crate) const fn at(offset: usize, reason: Reason) -> Self {
        Self { offset, reason }
    }

    pub const fn offset(&self) -> usize {
        self.offset
    }

    pub const fn reason(&self) -> &Reason {
        &self.reason
    }
}

impl serde::de::Error for Invalid {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self {
            offset: 0,
            reason: Reason::Custom(msg.to_string()),
        }
    }

    fn unknown_field(field: &str, _expected: &'static [&'static str]) -> Self {
        Self {
            offset: 0,
            reason: Reason::UnknownField(field.to_owned()),
        }
    }

    fn missing_field(field: &'static str) -> Self {
        Self {
            offset: 0,
            reason: Reason::MissingField(field),
        }
    }

    fn duplicate_field(field: &'static str) -> Self {
        Self {
            offset: 0,
            reason: Reason::DuplicateKey(field.to_owned()),
        }
    }
}
