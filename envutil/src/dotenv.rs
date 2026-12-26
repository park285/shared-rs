use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use zeroize::Zeroizing;

use crate::error::{DotenvProblem, Error};

#[cfg(test)]
mod tests;

const DEFAULT_PATH: &str = ".env";
const MAX_FILE_BYTES: usize = 1024 * 1024;

pub trait Target {
    fn bool_flag(&self, key: &str) -> Result<Option<bool>, Error>;
    fn path_value(&self, key: &str) -> Option<PathBuf>;
    fn contains_key(&self, key: &str) -> bool;
    fn insert_pair(&mut self, key: &str, value: &str);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DotenvOptions<'a> {
    pub enable_key: Option<&'a str>,
    pub path_key: Option<&'a str>,
}

pub fn apply<T: Target>(
    env: &mut T,
    path: Option<&Path>,
    options: DotenvOptions<'_>,
) -> Result<(), Error> {
    if let Some(key) = options.enable_key
        && !env.bool_flag(key)?.unwrap_or(false)
    {
        return Ok(());
    }
    let from_env = match path {
        Some(_) => None,
        None => options.path_key.and_then(|key| env.path_value(key)),
    };
    let target = path
        .or(from_env.as_deref())
        .unwrap_or_else(|| Path::new(DEFAULT_PATH));
    let Some(file) = open(target)? else {
        return Ok(());
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| Error::Io {
            action: "read dotenv file",
            path: target.to_path_buf(),
            source,
        })?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Dotenv {
            path: target.to_path_buf(),
            problem: DotenvProblem::TooLarge {
                limit: MAX_FILE_BYTES,
            },
        });
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::Dotenv {
        path: target.to_path_buf(),
        problem: DotenvProblem::NotUtf8,
    })?;
    for line in text.lines() {
        apply_line(env, line).map_err(|problem| Error::Dotenv {
            path: target.to_path_buf(),
            problem,
        })?;
    }
    Ok(())
}

fn open(path: &Path) -> Result<Option<File>, Error> {
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(errno) if errno == Errno::NOENT => return Ok(None),
        Err(errno) if errno == Errno::ISDIR => {
            return Err(Error::Dotenv {
                path: path.to_path_buf(),
                problem: DotenvProblem::Directory,
            });
        }
        Err(errno) => {
            return Err(Error::Io {
                action: "open dotenv file",
                path: path.to_path_buf(),
                source: errno.into(),
            });
        }
    };
    let opened = file.metadata().map_err(|source| Error::Io {
        action: "inspect dotenv file",
        path: path.to_path_buf(),
        source,
    })?;
    if opened.is_dir() {
        return Err(Error::Dotenv {
            path: path.to_path_buf(),
            problem: DotenvProblem::Directory,
        });
    }
    if !opened.is_file() {
        return Err(Error::Dotenv {
            path: path.to_path_buf(),
            problem: DotenvProblem::NotRegular,
        });
    }
    if u64::try_from(MAX_FILE_BYTES).is_ok_and(|limit| opened.len() > limit) {
        return Err(Error::Dotenv {
            path: path.to_path_buf(),
            problem: DotenvProblem::TooLarge {
                limit: MAX_FILE_BYTES,
            },
        });
    }
    Ok(Some(file))
}

fn apply_line<T: Target>(env: &mut T, line: &str) -> Result<(), DotenvProblem> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(());
    }
    let line = strip_export(line);
    let Some((key, value)) = line.split_once('=') else {
        return Ok(());
    };
    let key = key.trim();
    if key.is_empty() || env.contains_key(key) {
        return Ok(());
    }
    let value = unquote(value.trim());
    if key.contains('\0') || value.contains('\0') {
        return Err(DotenvProblem::Nul {
            key: key.to_owned(),
        });
    }
    env.insert_pair(key, value);
    Ok(())
}

fn strip_export(line: &str) -> &str {
    line.strip_prefix("export")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(line, str::trim_start)
}

fn unquote(value: &str) -> &str {
    let quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        &value[1..value.len() - 1]
    } else {
        value
    }
}
