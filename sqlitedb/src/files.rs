use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

use crate::error::Error;

pub fn private_directory(directory: &Path) -> Result<(), Error> {
    if let Err(error) = DirBuilder::new().mode(0o700).create(directory)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(Error::io("create database directory")(error));
    }
    let metadata = fs::metadata(directory).map_err(Error::io("database directory"))?;
    if !metadata.is_dir() {
        return Err(Error::NotDirectory(directory.to_path_buf()));
    }
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(Error::SharedDirectory {
            path: directory.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

pub fn lock(path: &Path) -> Result<File, Error> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(Error::io("open lock file"))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(errno) if errno == Errno::WOULDBLOCK => Err(Error::InUse),
        Err(errno) => Err(Error::io("lock database")(errno.into())),
    }
}
