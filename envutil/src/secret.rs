use std::fmt;
use std::fs::{File, Metadata};
use std::io::Read;
use std::mem;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use zeroize::Zeroizing;

use crate::error::{Error, SecretProblem};

const MAX_SECRET_BYTES: u64 = 64 * 1024;

#[cfg(test)]
mod tests;

pub struct SecretString(Zeroizing<String>);

impl SecretString {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub(crate) const fn from_zeroizing(value: Zeroizing<String>) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Zeroizing<String>> for SecretString {
    fn from(value: Zeroizing<String>) -> Self {
        Self(value)
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

pub fn read(file_key: &str, path: &Path) -> Result<SecretString, Error> {
    let fail = |problem| Error::Secret {
        file_key: file_key.to_owned(),
        path: path.to_path_buf(),
        problem,
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(errno) if errno == Errno::LOOP => return Err(fail(SecretProblem::Symlink)),
        Err(errno) => {
            return Err(Error::Io {
                action: "open secret file",
                path: path.to_path_buf(),
                source: errno.into(),
            });
        }
    };
    let metadata = file.metadata().map_err(|source| Error::Io {
        action: "inspect secret file",
        path: path.to_path_buf(),
        source,
    })?;
    check(&metadata).map_err(fail)?;
    read_secret_body(file, path, file_key)
}

fn check(metadata: &Metadata) -> Result<(), SecretProblem> {
    if !metadata.file_type().is_file() {
        return Err(SecretProblem::NotRegular);
    }
    let mode = metadata.mode() & 0o7777;
    if mode & 0o7177 != 0 || mode & 0o400 == 0 {
        return Err(SecretProblem::Permissions { mode });
    }
    if metadata.len() > MAX_SECRET_BYTES {
        return Err(SecretProblem::TooLarge {
            limit: MAX_SECRET_BYTES,
        });
    }
    Ok(())
}

fn read_secret_body(file: File, path: &Path, file_key: &str) -> Result<SecretString, Error> {
    let fail = |problem| Error::Secret {
        file_key: file_key.to_owned(),
        path: path.to_path_buf(),
        problem,
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_SECRET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| Error::Io {
            action: "read secret file",
            path: path.to_path_buf(),
            source,
        })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SECRET_BYTES {
        return Err(fail(SecretProblem::TooLarge {
            limit: MAX_SECRET_BYTES,
        }));
    }
    let raw = mem::take(&mut *bytes);
    let mut text = match String::from_utf8(raw) {
        Ok(text) => Zeroizing::new(text),
        Err(error) => {
            let _zeroized = Zeroizing::new(error.into_bytes());
            return Err(fail(SecretProblem::NotUtf8));
        }
    };
    trim_in_place(&mut text);
    if text.is_empty() {
        return Err(fail(SecretProblem::Empty));
    }
    Ok(SecretString::from_zeroizing(text))
}

fn trim_in_place(text: &mut String) {
    let end = text.trim_end().len();
    text.truncate(end);
    let start = text.len() - text.trim_start().len();
    if start > 0 {
        text.drain(..start);
    }
}
