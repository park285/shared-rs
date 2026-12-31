use std::assert_matches;
use tempfile::TempDir;

use super::{count, db_path, exec, open, options, query};
use crate::{Db, Error, Migration, Owner, WriteOptions};

const CREATE_FAMILY: &str = "
CREATE TABLE parent (id INTEGER PRIMARY KEY, label TEXT NOT NULL) STRICT;
CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES parent(id) ON DELETE CASCADE) STRICT;
INSERT INTO parent VALUES (1, 'a');
INSERT INTO child VALUES (10, 1);
";
const REBUILD_PARENT: &str = "
CREATE TABLE parent_next (id INTEGER PRIMARY KEY, label TEXT NOT NULL CHECK (label <> '')) STRICT;
INSERT INTO parent_next (id, label) SELECT id, label FROM parent;
DROP TABLE parent;
ALTER TABLE parent_next RENAME TO parent;
";
const CREATE_STRICT_FAMILY: &str = "
CREATE TABLE parent (id INTEGER PRIMARY KEY) STRICT;
CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES parent(id)) STRICT;
";

async fn foreign_keys(db: &Db<Owner>) -> i64 {
    db.write(WriteOptions::default(), |transaction| {
        transaction.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
    })
    .await
    .expect("foreign keys")
}

#[tokio::test]
async fn migrate_applies_once_and_rejects_drift() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    let migrations = vec![
        Migration::new("0001_create.sql", "CREATE TABLE t (v INTEGER) STRICT;"),
        Migration::new("0002_seed.sql", "INSERT INTO t VALUES (1);"),
    ];
    db.migrate(&migrations).await.expect("first migrate");
    db.migrate(&migrations).await.expect("second migrate");
    let seeded = count(&db, "t").await;
    let edited = vec![
        migrations[0].clone(),
        Migration::new("0002_seed.sql", "INSERT INTO t VALUES (2);"),
    ];
    let drift = db.migrate(&edited).await;
    let unknown = db.migrate(&migrations[..1]).await;
    let broken = [
        migrations,
        vec![Migration::new(
            "0003_broken.sql",
            "INSERT INTO t VALUES (3); INSERT INTO missing VALUES (1);",
        )],
    ]
    .concat();
    let failed = db.migrate(&broken).await;
    let verdicts = [
        matches!(drift, Err(Error::MigrationDrift { version: 2, .. })),
        matches!(
            unknown,
            Err(Error::UnknownMigration {
                applied: 2,
                known: 1
            })
        ),
        matches!(failed, Err(Error::MigrationFailed { .. })),
    ];
    assert_eq!((seeded, verdicts, count(&db, "t").await), (1, [true; 3], 1));
    db.close().await.expect("close");
}

#[tokio::test]
async fn migrate_requires_sorted_unique_sql_names() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    let lists = [
        vec![],
        vec![Migration::new("0001_a.sql", " \n")],
        vec![Migration::new("0001_a.txt", "SELECT 1;")],
        vec![
            Migration::new("0002_b.sql", "SELECT 1;"),
            Migration::new("0001_a.sql", "SELECT 1;"),
        ],
        vec![
            Migration::new("0001_a.sql", "SELECT 1;"),
            Migration::new("0001_a.sql", "SELECT 2;"),
        ],
    ];
    let mut rejected = 0;
    for migrations in lists {
        rejected += usize::from(matches!(
            db.migrate(&migrations).await,
            Err(Error::Migrations(_))
        ));
    }
    let ledgers: i64 = query(
        &db,
        "SELECT count(*) FROM sqlite_schema WHERE name = 'sqlitedb_migrations'".to_owned(),
    )
    .await;
    assert_eq!((rejected, ledgers), (5, 0));
    db.close().await.expect("close");
}

#[tokio::test]
async fn migrate_rebuilding_a_parent_keeps_its_children() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    let create = Migration::new("0001_create.sql", CREATE_FAMILY);
    db.migrate(std::slice::from_ref(&create))
        .await
        .expect("create");
    db.migrate(&[create, Migration::new("0002_rebuild.sql", REBUILD_PARENT)])
        .await
        .expect("rebuild");
    assert_eq!((count(&db, "child").await, foreign_keys(&db).await), (1, 1));
    db.close().await.expect("close");
}

#[tokio::test]
async fn migrate_rejects_foreign_key_violations() {
    let dir = TempDir::new().expect("dir");
    let db = open(&db_path(&dir), &options()).await;
    let create = Migration::new("0001_create.sql", CREATE_STRICT_FAMILY);
    db.migrate(std::slice::from_ref(&create))
        .await
        .expect("create");
    let rejected = db
        .migrate(&[
            create,
            Migration::new("0002_orphan.sql", "INSERT INTO child VALUES (10, 99);"),
        ])
        .await;
    exec(
        &db,
        "CREATE TABLE p (id INTEGER PRIMARY KEY) STRICT; CREATE TABLE c (p INTEGER REFERENCES p(id)) STRICT",
    )
    .await;
    let orphan = db
        .write(WriteOptions::default(), |transaction| {
            transaction.execute("INSERT INTO c VALUES (5)", [])
        })
        .await;
    assert_matches!(rejected, Err(Error::ForeignKeyViolation { .. }));
    assert_eq!(
        (
            count(&db, "sqlitedb_migrations").await,
            count(&db, "child").await,
            foreign_keys(&db).await,
            orphan.is_err(),
        ),
        (1, 0, 1, true)
    );
    db.close().await.expect("close");
}
