use sqlitedb::rusqlite;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Template(#[from] templates::Error),
    #[error(transparent)]
    Database(#[from] sqlitedb::Error),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error("cannot access template database or snapshot file")]
    File(#[from] std::io::Error),
    #[error("publication or initialized template database not found")]
    NotFound,
    #[error("invalid operation metadata, generation or rollback target")]
    InvalidOperation,
    #[error("operation ID already used by a different request")]
    OperationConflict,
    #[error("expected generation {expected}, found {actual}")]
    Conflict { expected: i64, actual: i64 },
    #[error("could not encode publication request")]
    Encode(#[from] serde_json::Error),
    #[error("invalid template snapshot or conflicting publication at the same generation")]
    InvalidSnapshot,
    #[error("invalid or oversized snapshot file")]
    SnapshotFile,
    #[error("snapshot directory must be absolute and writable only by its owner")]
    SnapshotDirectory,
    #[error("publication task failed")]
    Task(#[from] tokio::task::JoinError),
    #[error("publication expired before commit")]
    Expired,
    #[error("commit outcome unknown for operation {operation_id}")]
    CommitUnknown {
        operation_id: String,
        #[source]
        source: rusqlite::Error,
    },
}
