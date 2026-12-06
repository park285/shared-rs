use std::fmt::Write as _;
use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("sqlitedb: options: {}", .0.join("; "))]
    Options(Vec<String>),
    #[error("sqlitedb: invalid database path: {}", .0.display())]
    InvalidPath(PathBuf),
    #[error("sqlitedb: {action}")]
    Io {
        action: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("sqlitedb: database directory is not a directory: {}", .0.display())]
    NotDirectory(PathBuf),
    #[error("sqlitedb: database directory is accessible to group or others: {} has mode {mode:o}", path.display())]
    SharedDirectory { path: PathBuf, mode: u32 },
    #[error("sqlitedb: database is open in another process")]
    InUse,
    #[error("sqlitedb: settings not applied: {0}")]
    Settings(String),
    #[error("sqlitedb: {action}")]
    Sqlite {
        action: &'static str,
        #[source]
        source: rusqlite::Error,
    },
    #[error("sqlitedb: {0}")]
    Migrations(String),
    #[error("sqlitedb: {action} {name}")]
    MigrationFailed {
        action: &'static str,
        name: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error(
        "sqlitedb: applied migration differs from the embedded migration: version {version} {name}"
    )]
    MigrationDrift { version: i64, name: String },
    #[error(
        "sqlitedb: database has migrations this binary does not know: {applied} applied, {known} known"
    )]
    UnknownMigration { applied: usize, known: usize },
    #[error("sqlitedb: migration left rows that violate foreign keys: {table} references {parent}")]
    ForeignKeyViolation { table: String, parent: String },
    #[error(
        "sqlitedb: wal checkpoint did not complete: {readers} readers of this process are still open"
    )]
    CheckpointIncomplete { readers: usize },
    #[error("sqlitedb: write deadline passed")]
    Deadline,
    #[error("sqlitedb: database is closed")]
    Closed,
    #[error("sqlitedb: runtime shut down first")]
    Shutdown,
    #[error("{}", format_joined(.0))]
    Joined(Vec<Self>),
}

impl Error {
    pub(crate) fn sqlite(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sqlite { action, source }
    }

    pub(crate) fn io(action: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io { action, source }
    }

    pub(crate) fn join(results: impl IntoIterator<Item = Result<(), Self>>) -> Result<(), Self> {
        let mut errors: Vec<Self> = results.into_iter().filter_map(Result::err).collect();
        if errors.len() > 1 {
            return Err(Self::Joined(errors));
        }
        errors.pop().map_or(Ok(()), Err)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(source: rusqlite::Error) -> Self {
        Self::Sqlite {
            action: "query",
            source,
        }
    }
}

fn format_joined(errors: &[Error]) -> String {
    let mut out = String::new();
    for (index, error) in errors.iter().enumerate() {
        if index > 0 {
            out.push_str("; ");
        }
        let _ = write!(out, "{error}");
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            let _ = write!(out, ": {cause}");
            source = std::error::Error::source(cause);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::Error;

    #[test]
    fn joined_errors_show_every_chain_and_end_the_source_chain() {
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let joined = Error::Joined(vec![
            Error::Io {
                action: "open",
                source: refused,
            },
            Error::Shutdown,
        ]);
        assert_eq!(
            joined.to_string(),
            "sqlitedb: open: permission denied; sqlitedb: runtime shut down first"
        );
        assert!(joined.source().is_none());
    }
}
