use std::borrow::Cow;
use std::time::SystemTime;

use aws_lc_rs::digest::{Digest, SHA256, digest};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::error::Error;

const CREATE_LEDGER_SQL: &str = include_str!("../queries/create_migration_ledger.sql");
const INSERT_MIGRATION_SQL: &str = include_str!("../queries/insert_migration.sql");
const SELECT_MIGRATIONS_SQL: &str = include_str!("../queries/select_migrations.sql");
const FOREIGN_KEYS_OFF_SQL: &str = include_str!("../queries/foreign_keys_off.sql");
const FOREIGN_KEYS_ON_SQL: &str = include_str!("../queries/foreign_keys_on.sql");
const FOREIGN_KEYS_STATE_SQL: &str = include_str!("../queries/foreign_keys_state.sql");
const FOREIGN_KEY_CHECK_SQL: &str = include_str!("../queries/foreign_key_check.sql");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    pub name: Cow<'static, str>,
    pub sql: Cow<'static, str>,
}

impl Migration {
    pub const fn from_static(name: &'static str, sql: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            sql: Cow::Borrowed(sql),
        }
    }

    pub fn new(name: impl Into<Cow<'static, str>>, sql: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            sql: sql.into(),
        }
    }

    fn sum(&self) -> Digest {
        digest(&SHA256, self.sql.as_bytes())
    }
}

struct Applied {
    version: i64,
    name: String,
    sum: Vec<u8>,
}

pub fn validate(migrations: &[Migration]) -> Result<(), Error> {
    if migrations.is_empty() {
        return Err(Error::Migrations("no migrations".to_owned()));
    }
    if let Some(blank) = migrations
        .iter()
        .find(|migration| migration.name.is_empty() || migration.sql.trim().is_empty())
    {
        return Err(Error::Migrations(format!(
            "migration {:?} has no name or body",
            blank.name
        )));
    }
    if let Some(foreign) = migrations
        .iter()
        .find(|migration| !migration.name.ends_with(".sql"))
    {
        return Err(Error::Migrations(format!(
            "migration {} is not a .sql file",
            foreign.name
        )));
    }
    migrations
        .array_windows()
        .find(|[first, second]| first.name >= second.name)
        .map_or(Ok(()), |[first, second]| {
            Err(Error::Migrations(order_problem(first, second)))
        })
}

fn order_problem(first: &Migration, second: &Migration) -> String {
    if first.name == second.name {
        format!("duplicate migration {}", first.name)
    } else {
        format!("migration {} is listed before {}", first.name, second.name)
    }
}

pub fn verify_migrations(
    connection: &Connection,
    migrations: &[Migration],
) -> Result<usize, Error> {
    validate(migrations)?;
    let applied = read_ledger(connection)?;
    check_ledger(&applied, migrations)?;
    Ok(applied.len())
}

pub fn apply(connection: &mut Connection, migrations: &[Migration]) -> Result<(), Error> {
    connection
        .execute_batch(FOREIGN_KEYS_OFF_SQL)
        .map_err(Error::sqlite("disable foreign keys for migration"))?;
    let applied = apply_in_transaction(connection, migrations);
    let restored = restore_foreign_keys(connection);
    Error::join([applied, restored])
}

fn apply_in_transaction(
    connection: &mut Connection,
    migrations: &[Migration],
) -> Result<(), Error> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::sqlite("begin"))?;
    transaction
        .execute_batch(CREATE_LEDGER_SQL)
        .map_err(Error::sqlite("create migration ledger"))?;
    let applied = read_ledger(&transaction)?;
    check_ledger(&applied, migrations)?;
    if applied.len() < migrations.len() {
        let applied_at = unix_millis_now();
        for (version, migration) in (1_i64..).zip(migrations).skip(applied.len()) {
            record(&transaction, version, migration, applied_at)?;
        }
        check_foreign_keys(&transaction)?;
    }
    transaction
        .commit()
        .map_err(Error::sqlite("commit migrations"))
}

fn read_ledger(connection: &Connection) -> Result<Vec<Applied>, Error> {
    let mut statement = connection
        .prepare(SELECT_MIGRATIONS_SQL)
        .map_err(Error::sqlite("read migration ledger"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(Applied {
                version: row.get(0)?,
                name: row.get(1)?,
                sum: row.get(2)?,
            })
        })
        .map_err(Error::sqlite("read migration ledger"))?;
    rows.collect::<Result<_, _>>()
        .map_err(Error::sqlite("scan migration ledger"))
}

fn check_ledger(applied: &[Applied], migrations: &[Migration]) -> Result<(), Error> {
    if applied.len() > migrations.len() {
        return Err(Error::UnknownMigration {
            applied: applied.len(),
            known: migrations.len(),
        });
    }
    applied
        .iter()
        .zip((1_i64..).zip(migrations))
        .find(|(row, (version, migration))| {
            row.version != *version
                || row.name != migration.name
                || row.sum.as_slice() != migration.sum().as_ref()
        })
        .map_or(Ok(()), |(row, _)| {
            Err(Error::MigrationDrift {
                version: row.version,
                name: row.name.clone(),
            })
        })
}

fn record(
    transaction: &Transaction<'_>,
    version: i64,
    migration: &Migration,
    applied_at: i64,
) -> Result<(), Error> {
    let failed = |action| {
        move |source| Error::MigrationFailed {
            action,
            name: migration.name.clone().into_owned(),
            source,
        }
    };
    transaction
        .execute_batch(&migration.sql)
        .map_err(failed("apply migration"))?;
    transaction
        .execute(
            INSERT_MIGRATION_SQL,
            params![
                version,
                migration.name,
                migration.sum().as_ref(),
                applied_at
            ],
        )
        .map_err(failed("record migration"))?;
    Ok(())
}

fn check_foreign_keys(transaction: &Transaction<'_>) -> Result<(), Error> {
    let violation = transaction
        .query_row(FOREIGN_KEY_CHECK_SQL, [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .map_err(Error::sqlite("check foreign keys"))?;
    violation.map_or(Ok(()), |(table, parent)| {
        Err(Error::ForeignKeyViolation { table, parent })
    })
}

fn restore_foreign_keys(connection: &Connection) -> Result<(), Error> {
    connection
        .execute_batch(FOREIGN_KEYS_ON_SQL)
        .map_err(Error::sqlite("restore foreign keys after migration"))?;
    let enforced: i64 = connection
        .query_row(FOREIGN_KEYS_STATE_SQL, [], |row| row.get(0))
        .map_err(Error::sqlite("read foreign keys after migration"))?;
    if enforced == 1 {
        Ok(())
    } else {
        Err(Error::Settings(format!(
            "foreign_keys={enforced} after migration"
        )))
    }
}

fn unix_millis_now() -> i64 {
    match SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(error) => {
            let millis = i64::try_from(error.duration().as_millis()).unwrap_or(i64::MAX);
            millis.saturating_neg()
        }
    }
}
