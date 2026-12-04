use std::{error, fmt, io};

#[derive(Debug)]
pub struct Error {
    message: String,
    source: Option<io::Error>,
}

impl Error {
    pub(crate) const fn new(message: String) -> Self {
        Self {
            message,
            source: None,
        }
    }

    pub(crate) const fn io(message: String, source: io::Error) -> Self {
        Self {
            message,
            source: Some(source),
        }
    }

    pub(crate) fn invalid(kind: &str, key: &str, cause: &str) -> Self {
        Self::new(format!("envutil: invalid {kind} env {key} ({cause})"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source {
            Some(source) => write!(formatter, "{}: {source}", self.message),
            None => formatter.write_str(&self.message),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source as &(dyn error::Error + 'static))
    }
}
