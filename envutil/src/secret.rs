use std::fmt;
use std::mem;
use std::path::Path;

use zeroize::Zeroizing;

use crate::error::{Error, ReadError, SecretProblem};
use crate::protected::{FileAccess, read_protected};

const MAX_SECRET_BYTES: u64 = 64 * 1024;

#[cfg(test)]
mod tests;

pub struct SecretString(Zeroizing<String>);

impl SecretString {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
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
    let mut bytes =
        read_protected(path, MAX_SECRET_BYTES, FileAccess::GroupReadable).map_err(|error| {
            match error {
                ReadError::Io { action, source } => Error::Io {
                    action,
                    path: path.to_path_buf(),
                    source,
                },
                ReadError::Refused(problem) => fail(problem),
            }
        })?;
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
    Ok(SecretString::from(text))
}

fn trim_in_place(text: &mut String) {
    let end = text.trim_end().len();
    text.truncate(end);
    let start = text.len() - text.trim_start().len();
    if start > 0 {
        text.drain(..start);
    }
}
