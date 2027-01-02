use std::fmt::Write;
use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use sqlitedb::rusqlite::{Connection, Transaction, params};
use sqlitedb::{Db, WriteError, WriteOptions};
use templates::{Bundle, Catalog, Scope};

use crate::{
    error::Error,
    publication::{Action, Operation, Publication},
    read,
};

pub struct Request {
    op: Operation,
    target: Option<i64>,
    pub catalog: Arc<Catalog>,
    fingerprint: String,
}

impl Request {
    pub fn new(op: Operation, target: Option<i64>, catalog: Catalog) -> Result<Self, Error> {
        if op.expected_generation < 0
            || op.expected_generation == i64::MAX
            || [&op.id, &op.actor, &op.reason]
                .into_iter()
                .any(|s| s.trim().is_empty() || s.contains('\0'))
        {
            return Err(Error::InvalidOperation);
        }
        let encoded = serde_json::to_vec(&("v1", &op, target, catalog.bundle()))?;
        let mut fingerprint = String::with_capacity(64);
        for byte in digest(&SHA256, &encoded).as_ref() {
            write!(fingerprint, "{byte:02x}").expect("writing to a string");
        }
        Ok(Self {
            op,
            target,
            catalog: Arc::new(catalog),
            fingerprint,
        })
    }

    fn previous(&self, conn: &Connection) -> Result<Option<Publication>, Error> {
        let Some((record, fingerprint)) = read::operation(conn, &self.op.id)? else {
            return Ok(None);
        };
        if record.actor != self.op.actor || fingerprint != self.fingerprint {
            return Err(Error::OperationConflict);
        }
        Ok(Some(record))
    }

    fn apply(&self, tx: &Transaction<'_>) -> Result<Publication, Error> {
        if let Some(previous) = self.previous(tx)? {
            return Ok(previous);
        }
        let expected = self.op.expected_generation;
        let actual = read::current(tx)?;
        if expected != actual {
            return Err(Error::Conflict { expected, actual });
        }
        let bundle = self.catalog.bundle();
        let action = if self.target.is_some() {
            Action::Rollback
        } else {
            insert_bundle(tx, bundle)?;
            Action::Publish
        };
        let record = Publication {
            generation: expected + 1,
            bundle_id: bundle.id.clone(),
            action,
            operation_id: self.op.id.clone(),
            actor: self.op.actor.clone(),
            reason: self.op.reason.clone(),
            published_at_ms: now()?,
        };
        insert_publication(tx, &record, &self.fingerprint)?;
        Ok(record)
    }

    pub async fn commit(self: &Arc<Self>, db: &Db) -> Result<Publication, Error> {
        let task = Arc::clone(self);
        match db
            .write(WriteOptions::default(), move |tx| task.apply(tx))
            .await
        {
            Ok(record) => Ok(record),
            Err(WriteError::Aborted(error)) => Err(error),
            Err(WriteError::NotStarted(error) | WriteError::RolledBack(error)) => Err(error.into()),
            Err(WriteError::Expired) => Err(Error::Expired),
            Err(WriteError::CommitUnknown(source)) => self.recover(db, source).await,
        }
    }

    pub async fn recover(
        self: &Arc<Self>,
        db: &Db,
        source: sqlitedb::rusqlite::Error,
    ) -> Result<Publication, Error> {
        let check = Arc::clone(self);
        match db.read(move |conn| check.previous(conn)).await {
            Ok(Some(record)) => Ok(record),
            Err(Error::OperationConflict) => Err(Error::OperationConflict),
            _ => Err(Error::CommitUnknown {
                operation_id: self.op.id.clone(),
                source,
            }),
        }
    }
}

fn insert_bundle(tx: &Transaction<'_>, bundle: &Bundle) -> Result<(), Error> {
    tx.execute(
        include_str!("../queries/insert_bundle.sql"),
        params![bundle.id, bundle.contract_id, bundle.defaults_ref],
    )?;
    let mut insert = tx.prepare(include_str!("../queries/insert_text.sql"))?;
    for entry in &bundle.entries {
        let (scope, scope_ref) = match &entry.scope {
            Scope::Base => ("base", ""),
            Scope::Global => ("global", ""),
            Scope::Room(id) => ("room", id.as_str()),
            Scope::Channel(id) => ("channel", id.as_str()),
        };
        let key = &entry.key;
        insert.execute(params![
            bundle.id,
            key.name,
            key.locale,
            key.variant,
            scope,
            scope_ref,
            entry.body
        ])?;
    }
    Ok(())
}

fn insert_publication(
    tx: &Transaction<'_>,
    record: &Publication,
    fingerprint: &str,
) -> Result<(), Error> {
    let action = match record.action {
        Action::Publish => "publish",
        Action::Rollback => "rollback",
    };
    tx.execute(
        include_str!("../queries/insert_publication.sql"),
        params![
            record.generation,
            record.bundle_id,
            action,
            record.operation_id,
            fingerprint,
            record.actor,
            record.reason,
            record.published_at_ms
        ],
    )?;
    Ok(())
}

fn now() -> Result<i64, Error> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .ok_or(Error::InvalidOperation)
}
