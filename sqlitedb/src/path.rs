use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::error::Error;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DbPath(PathBuf);

impl DbPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }

    pub(crate) fn directory(&self) -> &Path {
        self.0.parent().unwrap_or(&self.0)
    }

    pub(crate) fn sibling(&self, suffix: &str) -> PathBuf {
        let mut path = OsString::from(self.0.as_os_str());
        path.push(suffix);
        PathBuf::from(path)
    }
}

impl AsRef<Path> for DbPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl From<DbPath> for PathBuf {
    fn from(path: DbPath) -> Self {
        path.0
    }
}

impl TryFrom<PathBuf> for DbPath {
    type Error = Error;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        if is_valid_db_path(&path) {
            Ok(Self(path))
        } else {
            Err(Error::InvalidPath(path))
        }
    }
}

impl TryFrom<&Path> for DbPath {
    type Error = Error;

    fn try_from(path: &Path) -> Result<Self, Self::Error> {
        Self::try_from(path.to_path_buf())
    }
}

fn is_valid_db_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && path.is_absolute()
        && path.file_name().is_some()
        && !path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}
