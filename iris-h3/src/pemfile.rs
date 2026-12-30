#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;

use rustix::fs::{Mode, OFlags};

pub const MAX_PEM_BYTES: usize = 1 << 20;

fn open(path: &Path) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(rustix::fs::open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn read_bounded(file: File, bytes: &mut Vec<u8>) -> io::Result<()> {
    file.take(MAX_PEM_BYTES as u64 + 1).read_to_end(bytes)?;
    if bytes.len() > MAX_PEM_BYTES {
        return Err(io::Error::new(
            ErrorKind::FileTooLarge,
            format!("larger than {MAX_PEM_BYTES} bytes"),
        ));
    }
    Ok(())
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    read_bounded(open(path)?, &mut bytes)?;
    Ok(bytes)
}

#[cfg(feature = "server")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyFileAccess {
    #[default]
    GroupReadable,
    OwnerOnly,
}

#[cfg(feature = "server")]
pub fn read_key(path: &Path, access: KeyFileAccess) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    use envutil::{FileAccess, ReadError, SecretProblem, read_protected};

    let limit = MAX_PEM_BYTES as u64;
    let read = match access {
        KeyFileAccess::GroupReadable => {
            let resolved = std::fs::canonicalize(path)?;
            read_protected(&resolved, limit, FileAccess::GroupReadable)
        }
        KeyFileAccess::OwnerOnly => read_protected(path, limit, FileAccess::OwnerOnly),
    };
    read.map_err(|error| match error {
        ReadError::Io { source, .. } => source,
        ReadError::Refused(SecretProblem::NotRegular) => {
            io::Error::new(ErrorKind::InvalidInput, error)
        }
        ReadError::Refused(SecretProblem::TooLarge { .. }) => {
            io::Error::new(ErrorKind::FileTooLarge, error)
        }
        refused => io::Error::new(ErrorKind::PermissionDenied, refused),
    })
}
