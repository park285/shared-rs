use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub const FILE_MODE: u32 = 0o640;
pub const DIR_MODE: u32 = 0o750;
const SPECIAL_BITS: u32 = 0o7777;
const SET_GID: u32 = 0o2000;
const DIR_KEPT_BITS: u32 = 0o3000;
const O_PATH: i32 = 0o10_000_000;
pub const O_NONBLOCK: i32 = 0o4_000;
#[cfg(target_arch = "x86_64")]
const O_NOFOLLOW: i32 = 0o400_000;
#[cfg(target_arch = "aarch64")]
const O_NOFOLLOW: i32 = 0o100_000;
const _: () = assert!(
    cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    "O_PATH, O_NONBLOCK and O_NOFOLLOW values are the x86_64 and aarch64 Linux ones"
);

#[derive(Debug)]
pub enum PermError {
    Symlink,
    NotDirectory,
    Directory,
    NotRegular,
    Changed,
    Mode { got: u32, want: u32 },
    Io(&'static str, io::Error),
}

impl std::fmt::Display for PermError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Symlink => f.write_str("log path is a symlink"),
            Self::NotDirectory => f.write_str("log dir path is not directory"),
            Self::Directory => f.write_str("log path is directory"),
            Self::NotRegular => f.write_str("log path is not a regular file"),
            Self::Changed => f.write_str("log path changed during permission update"),
            Self::Mode { got, want } => write!(f, "log path mode {got:o}, want {want:o}"),
            Self::Io(action, _) => f.write_str(action),
        }
    }
}

impl PermError {
    pub fn describe(&self, path: &Path) -> String {
        let path = path.display();
        match self {
            Self::Symlink => format!("log path is a symlink: {path}"),
            Self::NotDirectory => format!("log dir path is not directory: {path}"),
            Self::Directory => format!("log path is directory: {path}"),
            Self::NotRegular => format!("log path is not a regular file: {path}"),
            Self::Changed => format!("log path changed during permission update: {path}"),
            Self::Mode { got, want } => format!("log path {path}: mode {got:o}, want {want:o}"),
            Self::Io(action, error) => format!("{action}: {error}"),
        }
    }
}

impl std::error::Error for PermError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(_, error) => Some(error),
            _ => None,
        }
    }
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

fn io(action: &'static str) -> impl FnOnce(io::Error) -> PermError {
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
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_NOFOLLOW)
        .open(path)
        .map_err(io("open log path for chmod"))?;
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
    let mut opened = open_guarded(path, OpenOptions::new().read(true));
    if observed.is_file()
        && matches!(&opened, Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
    {
        opened = open_guarded(path, OpenOptions::new().append(true));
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

fn open_guarded(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    options.custom_flags(O_NONBLOCK | O_NOFOLLOW).open(path)
}

fn require_mode(updated: &Metadata, want: u32) -> Result<(), PermError> {
    let got = updated.mode() & SPECIAL_BITS;
    if got == want || got == want & !SET_GID {
        Ok(())
    } else {
        Err(PermError::Mode { got, want })
    }
}
