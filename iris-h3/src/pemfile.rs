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
fn read_key_bounded(mut file: File, hint: usize) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    let initial = hint.min(MAX_PEM_BYTES).saturating_add(1);
    let mut bytes = zeroize::Zeroizing::new(vec![0u8; initial]);
    let mut filled = 0;
    loop {
        if filled == bytes.len() {
            if bytes.len() > MAX_PEM_BYTES {
                return Err(io::Error::new(
                    ErrorKind::FileTooLarge,
                    format!("larger than {MAX_PEM_BYTES} bytes"),
                ));
            }
            let mut grown = zeroize::Zeroizing::new(vec![0u8; MAX_PEM_BYTES + 1]);
            grown[..filled].copy_from_slice(&bytes[..filled]);
            bytes = grown;
        }
        match file.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    if filled > MAX_PEM_BYTES {
        return Err(io::Error::new(
            ErrorKind::FileTooLarge,
            format!("larger than {MAX_PEM_BYTES} bytes"),
        ));
    }
    bytes.truncate(filled);
    Ok(bytes)
}

#[cfg(feature = "server")]
pub fn read_key(path: &Path) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    use std::os::unix::fs::PermissionsExt;
    let file = open(path)?;
    let metadata = file.metadata()?;
    let mode = metadata.permissions().mode() & 0o7777;
    if mode & 0o7137 != 0 || mode & 0o400 == 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "private key permissions are too broad",
        ));
    }
    let hint = usize::try_from(metadata.len()).unwrap_or(MAX_PEM_BYTES);
    read_key_bounded(file, hint)
}
