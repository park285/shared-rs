use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;

use rustix::fs::{Mode, OFlags};

use crate::error::Error;

const MAX_SECRET_BYTES: u64 = 64 * 1024;

#[cfg(test)]
mod tests;

pub fn read(file_key: &str, path: &str) -> Result<String, Error> {
    let describe =
        |problem: &str| format!("envutil: secret file: {file_key} path {path:?} {problem}");
    let before = fs::symlink_metadata(path)
        .map_err(|error| Error::io(describe("is not readable"), error))?;
    check(&before).map_err(|problem| Error::new(describe(&problem)))?;
    let file = open(path).map_err(|error| Error::io(describe("is not readable"), error))?;
    let opened = file
        .metadata()
        .map_err(|error| Error::io(describe("cannot be inspected"), error))?;
    check(&opened).map_err(|problem| Error::new(describe(&problem)))?;
    if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
        return Err(Error::new(describe("changed while opening")));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SECRET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::io(describe("cannot be read"), error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SECRET_BYTES {
        return Err(Error::new(describe(&format!(
            "is larger than {MAX_SECRET_BYTES} bytes"
        ))));
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::new(describe("is not valid UTF-8")))?;
    let value = text.trim();
    if value.is_empty() {
        return Err(Error::new(describe("is empty")));
    }
    Ok(value.to_owned())
}

fn check(metadata: &Metadata) -> Result<(), String> {
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return Err("must not be a symlink".to_owned());
    }
    if !kind.is_file() {
        return Err("must be a regular file".to_owned());
    }
    let permissions = metadata.mode() & 0o777;
    if permissions & 0o400 == 0 || permissions & 0o137 != 0 {
        return Err(format!(
            "has insecure permissions {}",
            symbolic(permissions)
        ));
    }
    Ok(())
}

fn open(path: &str) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(File::from(rustix::fs::open(path, flags, Mode::empty())?))
}

fn symbolic(permissions: u32) -> String {
    let marks = b"rwxrwxrwx".iter().enumerate().map(|(index, mark)| {
        if permissions & (0o400 >> index) == 0 {
            '-'
        } else {
            char::from(*mark)
        }
    });
    std::iter::once('-').chain(marks).collect()
}
