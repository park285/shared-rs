use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("envutil: missing env {key}")]
    Missing { key: String },
    #[error("envutil: {key} and {key}_FILE are both set")]
    Conflict { key: String },
    #[error("envutil: env {key} is not valid UTF-8")]
    NotUtf8 { key: String },
    #[error("envutil: invalid {kind} env {key}")]
    Parse { key: String, kind: &'static str },
    #[error("envutil: secret file {file_key} path {}: {problem}", path.display())]
    Secret {
        file_key: String,
        path: PathBuf,
        problem: SecretProblem,
    },
    #[error("envutil: dotenv path {}: {problem}", path.display())]
    Dotenv {
        path: PathBuf,
        problem: DotenvProblem,
    },
    #[error("envutil: {action} at {}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    #[error("cannot {action}")]
    Io {
        action: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("secret file {0}")]
    Refused(#[from] SecretProblem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SecretProblem {
    #[error("must not be a symlink")]
    Symlink,
    #[error("path must not contain a symlink")]
    SymlinkInPath,
    #[error("must be a regular file")]
    NotRegular,
    #[error("has insecure permissions {mode:04o}")]
    Permissions { mode: u32 },
    #[error("is not owned by the running user")]
    Owner,
    #[error("is owned by uid {uid}, not by root or the running user")]
    UntrustedOwner { uid: u32 },
    #[error("is larger than {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("is not valid UTF-8")]
    NotUtf8,
    #[error("is empty")]
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DotenvProblem {
    #[error("must not be a directory")]
    Directory,
    #[error("must be a regular file")]
    NotRegular,
    #[error("is larger than {limit} bytes")]
    TooLarge { limit: usize },
    #[error("is not valid UTF-8")]
    NotUtf8,
    #[error("entry {key} contains a NUL byte")]
    Nul { key: String },
}
