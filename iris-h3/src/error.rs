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
    stream_scoped: bool,
}

fn ends_only_the_stream(source: &Source) -> bool {
    matches!(
        source.downcast_ref::<StreamError>(),
        Some(
            StreamError::StreamError { .. }
                | StreamError::RemoteTerminate { .. }
                | StreamError::HeaderTooBig { .. }
        )
    )
}

impl Error {
    pub(crate) fn new(kind: Kind, message: impl std::fmt::Display) -> Self {
        Self {
            kind,
            context: Some(message.to_string()),
            source: None,
            stream_scoped: false,
        }
    }

    pub(crate) fn wrapped(kind: Kind, source: impl Into<Source>) -> Self {
        let source = source.into();
        Self {
            kind,
            context: None,
            stream_scoped: ends_only_the_stream(&source),
            source: Some(source),
        }
    }

    pub(crate) fn caused(kind: Kind, context: &str, source: impl Into<Source>) -> Self {
        Self {
            context: Some(context.to_owned()),
            ..Self::wrapped(kind, source)
        }
    }

    pub(crate) fn request_body(context: &str, source: impl Into<Source>) -> Self {
        Self {
            stream_scoped: true,
            ..Self::caused(Kind::Failed, context, source)
        }
    }

    pub const fn kind(&self) -> Kind {
        self.kind
    }

    pub const fn is_stream_scoped(&self) -> bool {
        self.stream_scoped
    }

    fn message(&self) -> &str {
        self.context
            .as_deref()
            .unwrap_or_else(|| self.kind.default_message())
    }
}
