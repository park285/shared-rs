use std::fs::File;
use std::io::Read;
use std::path::Path;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use serde::Serialize;

use crate::contract::MAX_PROFILE_BYTES;

const READ_LIMIT: u64 = MAX_PROFILE_BYTES as u64 + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ProfileFileErrorCode {
    #[serde(rename = "profile_file_missing")]
    Missing,
    #[serde(rename = "profile_file_unreadable")]
    Unreadable,
    #[serde(rename = "profile_file_type_invalid")]
    TypeInvalid,
    #[serde(rename = "profile_file_changed")]
    Changed,
}

impl ProfileFileErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "profile_file_missing",
            Self::Unreadable => "profile_file_unreadable",
            Self::TypeInvalid => "profile_file_type_invalid",
            Self::Changed => "profile_file_changed",
        }
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>, ProfileFileErrorCode> {
    let descriptor = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|errno| match errno {
        Errno::LOOP => ProfileFileErrorCode::TypeInvalid,
        Errno::NOENT => ProfileFileErrorCode::Missing,
        _ => ProfileFileErrorCode::Unreadable,
    })?;
    let file = File::from(descriptor);
    let metadata = file
        .metadata()
        .map_err(|_| ProfileFileErrorCode::Unreadable)?;
    if !metadata.is_file() {
        return Err(ProfileFileErrorCode::TypeInvalid);
    }
    let mut raw = Vec::new();
    file.take(READ_LIMIT)
        .read_to_end(&mut raw)
        .map_err(|_| ProfileFileErrorCode::Unreadable)?;
    Ok(raw)
}
