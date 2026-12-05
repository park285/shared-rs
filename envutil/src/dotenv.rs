use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};

use rustix::fs::{Mode, OFlags};

use crate::env::Env;
use crate::error::{DotenvProblem, Error};

#[cfg(test)]
mod tests;

const DEFAULT_PATH: &str = ".env";
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_FILE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DotenvOptions<'a> {
    pub enable_key: Option<&'a str>,
    pub path_key: Option<&'a str>,
}

pub fn apply(env: &mut Env, options: DotenvOptions<'_>) -> Result<(), Error> {
    if let Some(key) = options.enable_key
        && !env.bool(key)?.unwrap_or(false)
    {
        return Ok(());
    }
    let path = match options.path_key {
        Some(key) => env.get(key)?.unwrap_or_else(|| DEFAULT_PATH.to_owned()),
        None => DEFAULT_PATH.to_owned(),
    };
    let fail = |problem| Error::Dotenv {
        path: path.clone(),
        problem,
    };
    let Some(file) = open(&path).map_err(fail)? else {
        return Ok(());
    };
    let mut reader = BufReader::new(file.take(MAX_FILE_BYTES as u64 + 1));
    let mut line = Vec::new();
    let mut total = 0;
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|error| fail(DotenvProblem::Read(error)))?;
        if read == 0 {
            return Ok(());
        }
        total += read;
        if total > MAX_FILE_BYTES {
            return Err(fail(DotenvProblem::TooLarge {
                limit: MAX_FILE_BYTES,
            }));
        }
        let body = line.trim_suffix(b"\n");
        if body.len() >= MAX_LINE_BYTES {
            return Err(fail(DotenvProblem::LineTooLong {
                limit: MAX_LINE_BYTES - 1,
            }));
        }
        let text = std::str::from_utf8(body).map_err(|_| fail(DotenvProblem::NotUtf8))?;
        apply_line(env, text).map_err(fail)?;
    }
}

fn open(path: &str) -> Result<Option<File>, DotenvProblem> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(DotenvProblem::Stat(error)),
    }
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = rustix::fs::open(path, flags, Mode::empty())
        .map(File::from)
        .map_err(|error| DotenvProblem::Open(error.into()))?;
    let opened = file.metadata().map_err(DotenvProblem::Stat)?;
    if opened.is_dir() {
        return Err(DotenvProblem::Directory);
    }
    if !opened.is_file() {
        return Err(DotenvProblem::NotRegular);
    }
    Ok(Some(file))
}

fn apply_line(env: &mut Env, line: &str) -> Result<(), DotenvProblem> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(());
    }
    let line = line.strip_prefix("export ").map_or(line, str::trim);
    let Some((key, value)) = line.split_once('=') else {
        return Ok(());
    };
    let key = key.trim();
    if key.is_empty() || env.contains(key) {
        return Ok(());
    }
    let value = unquote(value.trim());
    if key.contains('\0') || value.contains('\0') {
        return Err(DotenvProblem::Nul {
            key: key.to_owned(),
        });
    }
    env.insert(key, value);
    Ok(())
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
