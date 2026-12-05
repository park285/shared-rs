use std::{error, fmt, io};

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    NotUtf8 {
        key: String,
    },
    Invalid {
        kind: ValueKind,
        key: String,
        cause: Cause,
    },
    BothSet {
        key: String,
    },
    SecretFile {
        file_key: String,
        path: String,
        problem: SecretProblem,
    },
    Dotenv {
        path: String,
        problem: DotenvProblem,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Int,
    Int64,
    Bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Syntax,
    Range,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum SecretProblem {
    Unreadable(io::Error),
    Uninspectable(io::Error),
    Unread(io::Error),
    Symlink,
    NotRegular,
    Permissions(u32),
    Replaced,
    TooLarge { limit: u64 },
    NotUtf8,
    Empty,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum DotenvProblem {
    Stat(io::Error),
    Directory,
    NotRegular,
    Open(io::Error),
    Read(io::Error),
    LineTooLong { limit: usize },
    TooLarge { limit: usize },
    NotUtf8,
    Nul { key: String },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8 { key } => write!(formatter, "envutil: env {key} is not valid UTF-8"),
            Self::Invalid { kind, key, cause } => {
                write!(formatter, "envutil: invalid {kind} env {key} ({cause})")
            }
            Self::BothSet { key } => {
                write!(formatter, "envutil: {key} and {key}_FILE are both set")
            }
            Self::SecretFile {
                file_key,
                path,
                problem,
            } => write!(
                formatter,
                "envutil: secret file: {file_key} path {path:?} {problem}"
            ),
            Self::Dotenv { path, problem } => problem.write(formatter, path),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::SecretFile {
                problem:
                    SecretProblem::Unreadable(source)
                    | SecretProblem::Uninspectable(source)
                    | SecretProblem::Unread(source),
                ..
            }
            | Self::Dotenv {
                problem:
                    DotenvProblem::Stat(source)
                    | DotenvProblem::Open(source)
                    | DotenvProblem::Read(source),
                ..
            } => Some(source),
            _ => None,
        }
    }
}

impl fmt::Display for ValueKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Int => "int",
            Self::Int64 => "int64",
            Self::Bool => "bool",
        })
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Syntax => "invalid syntax",
            Self::Range => "value out of range",
        })
    }
}

impl fmt::Display for SecretProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(source) => write!(formatter, "is not readable: {source}"),
            Self::Uninspectable(source) => write!(formatter, "cannot be inspected: {source}"),
            Self::Unread(source) => write!(formatter, "cannot be read: {source}"),
            Self::Symlink => formatter.write_str("must not be a symlink"),
            Self::NotRegular => formatter.write_str("must be a regular file"),
            Self::Permissions(mode) => {
                formatter.write_str("has insecure permissions -")?;
                write_mode(formatter, *mode)
            }
            Self::Replaced => formatter.write_str("changed while opening"),
            Self::TooLarge { limit } => write!(formatter, "is larger than {limit} bytes"),
            Self::NotUtf8 => formatter.write_str("is not valid UTF-8"),
            Self::Empty => formatter.write_str("is empty"),
        }
    }
}

fn write_mode(formatter: &mut fmt::Formatter<'_>, mode: u32) -> fmt::Result {
    for (index, mark) in "rwxrwxrwx".chars().enumerate() {
        let granted = mode & (0o400 >> index) != 0;
        fmt::Write::write_char(formatter, if granted { mark } else { '-' })?;
    }
    Ok(())
}

impl DotenvProblem {
    fn write(&self, formatter: &mut fmt::Formatter<'_>, path: &str) -> fmt::Result {
        match self {
            Self::Stat(source) => write!(
                formatter,
                "envutil: stat dotenv file failed path={path}: {source}"
            ),
            Self::Directory => write!(formatter, "envutil: dotenv path is directory path={path}"),
            Self::NotRegular => write!(
                formatter,
                "envutil: dotenv file must be regular file path={path}"
            ),
            Self::Open(source) => write!(formatter, "envutil: open dotenv file {path}: {source}"),
            Self::Read(source) => write!(formatter, "envutil: read dotenv file {path}: {source}"),
            Self::LineTooLong { limit } => write!(
                formatter,
                "envutil: dotenv line is longer than {limit} bytes path={path}"
            ),
            Self::TooLarge { limit } => write!(
                formatter,
                "envutil: dotenv file is larger than {limit} bytes path={path}"
            ),
            Self::NotUtf8 => write!(
                formatter,
                "envutil: dotenv file is not valid UTF-8 path={path}"
            ),
            Self::Nul { key } => write!(
                formatter,
                "envutil: set env {key} from {path}: invalid argument"
            ),
        }
    }
}
