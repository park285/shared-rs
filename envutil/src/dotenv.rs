use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use crate::env::Env;
use crate::error::Error;

#[cfg(test)]
mod tests;

const DEFAULT_PATH: &str = ".env";
const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DotenvOptions<'a> {
    pub enable_key: Option<&'a str>,
    pub path_key: Option<&'a str>,
}

pub fn apply(env: &mut Env, options: DotenvOptions<'_>) -> Result<(), Error> {
    if let Some(key) = options.enable_key
        && !env.bool(key, false)?
    {
        return Ok(());
    }
    let path = match options.path_key {
        Some(key) => env.string(key, DEFAULT_PATH)?,
        None => DEFAULT_PATH.to_owned(),
    };
    let Some(file) = open(Path::new(&path))? else {
        return Ok(());
    };
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|error| Error::io(format!("envutil: read dotenv file {path}"), error))?;
        if read == 0 {
            return Ok(());
        }
        let body = line.strip_suffix(b"\n").unwrap_or(&line);
        if body.len() >= MAX_LINE_BYTES {
            return Err(Error::new(format!(
                "envutil: dotenv line is longer than {MAX_LINE_BYTES} bytes path={path}"
            )));
        }
        let text = std::str::from_utf8(body).map_err(|_| {
            Error::new(format!(
                "envutil: dotenv file is not valid UTF-8 path={path}"
            ))
        })?;
        apply_line(env, text, &path)?;
    }
}

fn open(path: &Path) -> Result<Option<File>, Error> {
    let shown = path.display();
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::io(
                format!("envutil: stat dotenv file failed path={shown}"),
                error,
            ));
        }
    };
    if metadata.is_dir() {
        return Err(Error::new(format!(
            "envutil: dotenv path is directory path={shown}"
        )));
    }
    File::open(path)
        .map(Some)
        .map_err(|error| Error::io(format!("envutil: open dotenv file {shown}"), error))
}

fn apply_line(env: &mut Env, line: &str, path: &str) -> Result<(), Error> {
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
        return Err(Error::new(format!(
            "envutil: set env {key} from {path}: invalid argument"
        )));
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
