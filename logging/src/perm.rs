use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rustix::fs::{Mode, OFlags, open};

pub const FILE_MODE: u32 = 0o640;
pub const DIR_MODE: u32 = 0o750;
const SPECIAL_BITS: u32 = 0o7777;
const SET_GID: u32 = 0o2000;
const DIR_KEPT_BITS: u32 = 0o3000;

#[derive(Debug, thiserror::Error)]
pub enum PermError {
    #[error("log path is a symlink")]
    Symlink,
    #[error("log dir path is not directory")]
    NotDirectory,
    #[error("log path is directory")]
    Directory,
    #[error("log path is not a regular file")]
    NotRegular,
    #[error("log path changed during permission update")]
    Changed,
    #[error("log path mode {got:o}, want {want:o}")]
    Mode { got: u32, want: u32 },
    #[error("{0}")]
    Io(&'static str, #[source] io::Error),
}

impl From<PermError> for io::Error {
    fn from(error: PermError) -> Self {
        let kind = match &error {
            PermError::Io(_, source) => source.kind(),
            _ => io::ErrorKind::Other,
        };
        let text = match std::error::Error::source(&error) {
            Some(source) => format!("{error}: {source}"),
            None => error.to_string(),
        };
        Self::new(kind, text)
    }
}

const fn io(action: &'static str) -> impl FnOnce(io::Error) -> PermError {
    move |error| PermError::Io(action, error)
}

pub fn ensure_dir(path: &Path) -> Result<(), PermError> {
    let info = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            DirBuilder::new()
                .recursive(true)
                .mode(DIR_MODE)
                .create(path)
                .map_err(io("create log dir failed"))?;
            fs::symlink_metadata(path)
        }
        other => other,
    }
    .map_err(io("stat log dir failed"))?;
    if info.is_symlink() {
        return Err(PermError::Symlink);
    }
    if !info.is_dir() {
        return Err(PermError::NotDirectory);
    }
    if info.mode() & 0o777 == DIR_MODE {
        return Ok(());
    }
    set_mode(path, &info, info.mode() & DIR_KEPT_BITS | DIR_MODE)
}

pub fn ensure_file(path: &Path) -> Result<(), PermError> {
    let info = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => match create_file(path) {
            Err(PermError::Io(_, error)) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs::symlink_metadata(path)
            }
            created => return created,
        },
        other => other,
    }
    .map_err(io("stat log file failed"))?;
    if info.is_symlink() {
        return Err(PermError::Symlink);
    }
    if info.is_dir() {
        return Err(PermError::Directory);
    }
    if !info.is_file() {
        return Err(PermError::NotRegular);
    }
    if info.mode() & SPECIAL_BITS == FILE_MODE {
        return Ok(());
    }
    set_mode(path, &info, FILE_MODE)
}

fn create_file(path: &Path) -> Result<(), PermError> {
    let file = OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)
        .map_err(io("create log file failed"))?;
    file.set_permissions(Permissions::from_mode(FILE_MODE))
        .map_err(io("chmod log file failed"))?;
    drop(file);
    let info = fs::symlink_metadata(path).map_err(io("verify log permissions"))?;
    if info.is_symlink() {
        return Err(PermError::Symlink);
    }
    let got = info.mode() & SPECIAL_BITS;
    if !info.is_file() || got != FILE_MODE {
        return Err(PermError::Mode {
            got,
            want: FILE_MODE,
        });
    }
    Ok(())
}

pub fn same_file(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino() && left.file_type() == right.file_type()
}

pub fn set_mode(path: &Path, observed: &Metadata, want: u32) -> Result<(), PermError> {
    let fd = open(path, OFlags::PATH | OFlags::NOFOLLOW, Mode::empty())
        .map_err(io::Error::from)
        .map_err(io("open log path for chmod"))?;
    let handle = File::from(fd);
    let opened = handle.metadata().map_err(io("stat opened log path"))?;
    if !same_file(observed, &opened) {
        return Err(PermError::Changed);
    }
    let link = format!("/proc/self/fd/{}", handle.as_raw_fd());
    match fs::set_permissions(link, Permissions::from_mode(want)) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return chmod_through_open(path, observed, want);
        }
        Err(error) => return Err(PermError::Io("chmod log path", error)),
    }
    let updated = handle.metadata().map_err(io("verify log permissions"))?;
    require_mode(&updated, want)
}

fn chmod_through_open(path: &Path, observed: &Metadata, want: u32) -> Result<(), PermError> {
    let mut opened = open_guarded(path, OFlags::RDONLY);
    if observed.is_file()
        && matches!(&opened, Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
    {
        opened = open_guarded(path, OFlags::WRONLY | OFlags::APPEND);
    }
    let file = opened.map_err(io("open log path for chmod"))?;
    let meta = file.metadata().map_err(io("stat opened log path"))?;
    if !same_file(observed, &meta) {
        return Err(PermError::Changed);
    }
    file.set_permissions(Permissions::from_mode(want))
        .map_err(io("chmod log path"))?;
    let updated = file.metadata().map_err(io("verify log permissions"))?;
    require_mode(&updated, want)
}

fn open_guarded(path: &Path, access: OFlags) -> io::Result<File> {
    open(
        path,
        access | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(io::Error::from)
}

fn require_mode(updated: &Metadata, want: u32) -> Result<(), PermError> {
    let got = updated.mode() & SPECIAL_BITS;
    if got == want || got == want & !SET_GID {
        Ok(())
    } else {
        Err(PermError::Mode { got, want })
    }
}
