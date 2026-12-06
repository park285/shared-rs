use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Config,
    Resolve,
    Unusable,
    Denied,
    TimedOut,
    Protocol,
    Unprocessed,
    Failed,
    Closed,
}

pub type Source = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
pub struct Error {
    kind: Kind,
    context: Option<String>,
    source: Option<Source>,
}

impl Error {
    pub(crate) fn new(kind: Kind, message: impl fmt::Display) -> Self {
        Self {
            kind,
            context: Some(message.to_string()),
            source: None,
        }
    }

    pub(crate) fn wrapped(kind: Kind, source: impl Into<Source>) -> Self {
        Self {
            kind,
            context: None,
            source: Some(source.into()),
        }
    }

    pub(crate) fn caused(kind: Kind, context: &str, source: impl Into<Source>) -> Self {
        Self {
            kind,
            context: Some(context.to_owned()),
            source: Some(source.into()),
        }
    }

    pub const fn kind(&self) -> Kind {
        self.kind
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.context.as_deref().unwrap_or(match self.kind {
            Kind::Config => "invalid h3 configuration",
            Kind::Resolve => "resolve h3 address",
            Kind::Unusable => "unusable h3 address",
            Kind::Denied => "h3 dial denied",
            Kind::TimedOut => "h3 timed out",
            Kind::Protocol => "h3 protocol violation",
            Kind::Unprocessed => "h3 request not processed",
            Kind::Failed => "h3 request failed",
            Kind::Closed => "h3 client closed",
        }))
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}
