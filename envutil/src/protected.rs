use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use rustix::io::Errno;
use zeroize::Zeroizing;

use crate::error::{ReadError, SecretProblem};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileAccess {
    Unrestricted,
    GroupReadable,
    OwnerOnly,
    TrustedOwner,
}

impl FileAccess {
    fn check(self, metadata: &Metadata) -> Result<(), SecretProblem> {
        let mode = metadata.mode() & 0o7777;
        let allowed = match self {
            Self::Unrestricted => true,
            Self::GroupReadable => mode & 0o7137 == 0 && mode & 0o400 != 0,
            Self::OwnerOnly => matches!(mode, 0o400 | 0o600),
            Self::TrustedOwner => mode & !0o644 == 0,
        };
        if !allowed {
            return Err(SecretProblem::Permissions { mode });
        }
        let uid = metadata.uid();
        let own = uid == rustix::process::geteuid().as_raw();
        match self {
            Self::OwnerOnly if !own => Err(SecretProblem::Owner),
            Self::TrustedOwner if !own && uid != 0 => Err(SecretProblem::UntrustedOwner { uid }),
            _ => Ok(()),
        }
    }
}

pub fn read_protected(
    path: &Path,
    limit: u64,
    access: FileAccess,
) -> Result<Zeroizing<Vec<u8>>, ReadError> {
    let file = open(path, access)?;
    let metadata = file.metadata().map_err(failed("inspect secret file"))?;
    if !metadata.is_file() {
        return Err(SecretProblem::NotRegular.into());
    }
    access.check(&metadata)?;
    if metadata.len() > limit {
        return Err(SecretProblem::TooLarge { limit }.into());
    }
    let capacity = usize::try_from(metadata.len().saturating_add(1)).unwrap_or(0);
    let mut bytes = Zeroizing::new(Vec::with_capacity(capacity));
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(failed("read secret file"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(SecretProblem::TooLarge { limit }.into());
    }
    Ok(bytes)
}

fn open(path: &Path, access: FileAccess) -> Result<File, ReadError> {
    let mut flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if access != FileAccess::Unrestricted {
        flags |= OFlags::NOFOLLOW;
    }
    let opened = if access == FileAccess::TrustedOwner {
        openat2(CWD, path, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS)
    } else {
        rustix::fs::open(path, flags, Mode::empty())
    };
    match opened {
        Ok(fd) => Ok(File::from(fd)),
        Err(Errno::LOOP) if access == FileAccess::TrustedOwner => {
            Err(SecretProblem::SymlinkInPath.into())
        }
        Err(Errno::LOOP) if flags.contains(OFlags::NOFOLLOW) => Err(SecretProblem::Symlink.into()),
        Err(errno) => Err(failed("open secret file")(errno.into())),
    }
}

fn failed(action: &'static str) -> impl FnOnce(io::Error) -> ReadError {
    move |source| ReadError::Io { action, source }
}
