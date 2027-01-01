use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use sqlitedb::DbPath;
use sqlitedb::rusqlite::Connection;
use templates::Bundle;

use crate::store::MIGRATIONS;
use crate::{error::Error, read};

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct OfflineStore {
    connection: Connection,
    _lock: File,
}

impl OfflineStore {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let path = DbPath::try_from(path)?;
        let path = path.as_path();
        let lock_path = path.with_added_extension("lock");
        check_files(path, &lock_path)?;
        let lock = File::open(lock_path)?;
        lock.try_lock_shared().map_err(io::Error::from)?;
        check_clean(path)?;
        Ok(Self {
            connection: sqlitedb::open_immutable(path)?,
            _lock: lock,
        })
    }

    pub fn load(&self, generation: Option<i64>) -> Result<(i64, Bundle), Error> {
        load_publication(&self.connection, generation)
    }
}

pub fn load_publication(
    connection: &Connection,
    generation: Option<i64>,
) -> Result<(i64, Bundle), Error> {
    if sqlitedb::verify_migrations(connection, MIGRATIONS)? != MIGRATIONS.len() {
        return Err(Error::NotFound);
    }
    let (generation, bundle) = read::load(connection, generation)?;
    if generation <= 0 {
        return Err(Error::InvalidSnapshot);
    }
    Ok((generation, bundle))
}

fn check_files(path: &Path, lock_path: &Path) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::NotFound)?.symlink_metadata()?;
    if !parent.is_dir() || parent.mode() & 0o777 != 0o700 {
        return Err(Error::SnapshotFile);
    }
    for item in [path, lock_path] {
        let info = item.symlink_metadata()?;
        if !info.is_file()
            || info.uid() != parent.uid()
            || info.mode() & 0o600 != 0o600
            || info.nlink() != 1
        {
            return Err(Error::SnapshotFile);
        }
    }
    Ok(())
}

fn check_clean(path: &Path) -> Result<(), Error> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut companion = OsString::from(path);
        companion.push(suffix);
        match PathBuf::from(companion).symlink_metadata() {
            Ok(_) => {
                return Err(Error::File(io::Error::other(
                    "template recovery required before offline inspection",
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
