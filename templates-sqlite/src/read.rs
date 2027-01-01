use sqlitedb::rusqlite::{self, Connection, OptionalExtension, Row, params};
use templates::{Bundle, Entry, Key, Scope};

use crate::{
    error::Error,
    publication::{Action, Publication},
};

pub fn initialized(conn: &Connection) -> Result<bool, Error> {
    Ok(
        conn.query_row(include_str!("../queries/initialized.sql"), [], |row| {
            row.get(0)
        })?,
    )
}

pub fn current(conn: &Connection) -> Result<i64, Error> {
    Ok(conn.query_row(include_str!("../queries/current.sql"), [], |row| row.get(0))?)
}

pub fn load(conn: &Connection, generation: Option<i64>) -> Result<(i64, Bundle), Error> {
    let tx = conn.unchecked_transaction()?;
    let (generation, mut bundle) = tx
        .query_row(
            include_str!("../queries/load_bundle.sql"),
            [generation],
            |row| {
                Ok((
                    row.get(0)?,
                    Bundle {
                        id: row.get(1)?,
                        contract_id: row.get(2)?,
                        defaults_ref: row.get(3)?,
                        entries: Vec::new(),
                    },
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    bundle.entries = tx
        .prepare(include_str!("../queries/load_text.sql"))?
        .query_map([&bundle.id], entry)?
        .collect::<Result<_, _>>()?;
    tx.commit()?;
    Ok((generation, bundle))
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let scope = match row.get_ref(3)?.as_str()? {
        "base" => Scope::Base,
        "global" => Scope::Global,
        "room" => Scope::Room(row.get(4)?),
        "channel" => Scope::Channel(row.get(4)?),
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(Entry {
        key: Key {
            name: row.get(0)?,
            locale: row.get(1)?,
            variant: row.get(2)?,
        },
        scope,
        body: row.get(5)?,
    })
}

fn publication(row: &Row<'_>) -> rusqlite::Result<Publication> {
    let action = match row.get_ref(2)?.as_str()? {
        "publish" => Action::Publish,
        "rollback" => Action::Rollback,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(Publication {
        generation: row.get(0)?,
        bundle_id: row.get(1)?,
        action,
        operation_id: row.get(3)?,
        actor: row.get(4)?,
        reason: row.get(5)?,
        published_at_ms: row.get(6)?,
    })
}

type Recorded = (Publication, String);

pub fn operation(conn: &Connection, id: &str) -> Result<Option<Recorded>, Error> {
    Ok(conn
        .query_row(include_str!("../queries/operation.sql"), [id], |row| {
            Ok((publication(row)?, row.get(7)?))
        })
        .optional()?)
}

pub fn history(
    conn: &Connection,
    before: Option<i64>,
    limit: u16,
) -> Result<Vec<Publication>, Error> {
    Ok(conn
        .prepare(include_str!("../queries/history.sql"))?
        .query_map(params![before, limit], publication)?
        .collect::<Result<_, _>>()?)
}
