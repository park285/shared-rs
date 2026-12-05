use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;

use rustix::fs::{Mode, OFlags};

use crate::error::{Error, SecretProblem};

const MAX_SECRET_BYTES: u64 = 64 * 1024;

#[cfg(test)]
mod tests;

pub fn read(file_key: &str, path: &str) -> Result<String, Error> {
    let fail = |problem| Error::SecretFile {
        file_key: file_key.to_owned(),
        path: path.to_owned(),
        problem,
    };
    let before =
        fs::symlink_metadata(path).map_err(|error| fail(SecretProblem::Unreadable(error)))?;
    check(&before).map_err(fail)?;
    let file = open(path).map_err(|error| fail(SecretProblem::Unreadable(error)))?;
    let opened = file
        .metadata()
        .map_err(|error| fail(SecretProblem::Uninspectable(error)))?;
    check(&opened).map_err(fail)?;
    if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
        return Err(fail(SecretProblem::Replaced));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SECRET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| fail(SecretProblem::Unread(error)))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SECRET_BYTES {
        return Err(fail(SecretProblem::TooLarge {
            limit: MAX_SECRET_BYTES,
        }));
    }
    let text = String::from_utf8(bytes).map_err(|_| fail(SecretProblem::NotUtf8))?;
    let value = text.trim();
    if value.is_empty() {
        return Err(fail(SecretProblem::Empty));
    }
    Ok(value.to_owned())
}

fn check(metadata: &Metadata) -> Result<(), SecretProblem> {
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return Err(SecretProblem::Symlink);
    }
    if !kind.is_file() {
        return Err(SecretProblem::NotRegular);
    }
    let permissions = metadata.mode() & 0o777;
    if permissions & 0o400 == 0 || permissions & 0o137 != 0 {
        return Err(SecretProblem::Permissions(permissions));
    }
    Ok(())
}

fn open(path: &str) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(File::from(rustix::fs::open(path, flags, Mode::empty())?))
}
