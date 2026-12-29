use h3::error::StreamError;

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

impl Kind {
    const fn default_message(self) -> &'static str {
        match self {
            Self::Config => "invalid h3 configuration",
            Self::Resolve => "resolve h3 address",
            Self::Unusable => "unusable h3 address",
            Self::Denied => "h3 dial denied",
            Self::TimedOut => "h3 timed out",
            Self::Protocol => "h3 protocol violation",
            Self::Unprocessed => "h3 request not processed",
            Self::Failed => "h3 request failed",
            Self::Closed => "h3 client closed",
        }
    }
}

pub type Source = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
#[error("{}", self.message())]
pub struct Error {
    kind: Kind,
    context: Option<String>,
    #[source]
    source: Option<Source>,
}

impl Error {
    pub(crate) fn new(kind: Kind, message: impl std::fmt::Display) -> Self {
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

    pub fn is_stream_scoped(&self) -> bool {
        self.source
            .as_deref()
            .and_then(|source| source.downcast_ref::<StreamError>())
            .is_some_and(|error| {
                matches!(
                    error,
                    StreamError::StreamError { .. }
                        | StreamError::RemoteTerminate { .. }
                        | StreamError::HeaderTooBig { .. }
                )
            })
    }

    fn message(&self) -> &str {
        self.context
            .as_deref()
            .unwrap_or_else(|| self.kind.default_message())
    }
}
