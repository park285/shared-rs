use std::cmp::Reverse;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::backup::Names;
use super::maintenance::{Plan, sorted_entries};
use super::perm::{self, FILE_MODE};
use super::{ARCHIVE_DIR, COMPRESS_SUFFIX};

pub fn move_and_prune(plan: &Plan) -> io::Result<()> {
    let dir = plan.dir();
    let archive = dir.join(ARCHIVE_DIR);
    perm::ensure_dir(&archive).map_err(|error| context("prepare archive dir", &error.into()))?;
    let names = plan.names();
    let suffix = format!("{}{COMPRESS_SUFFIX}", names.ext());
    let entries =
        sorted_entries(dir).map_err(|error| context("list compressed backups", &error))?;
    for entry in entries {
        if !entry.kind.is_dir() && names.matches(&entry.name, &suffix) {
            move_one(dir, &archive, &entry.name)?;
        }
    }
    prune(plan, &archive, &names, &suffix)
        .map_err(|error| context("prune archived backups", &error))
}

fn move_one(dir: &Path, archive: &Path, name: &str) -> io::Result<()> {
    let source = dir.join(name);
    let Some(observed) = regular_or_removed(&source)
        .map_err(|error| context(&format!("check compressed backup {name}"), &error))?
    else {
        return Ok(());
    };
    let original = dir.join(name.trim_suffix(COMPRESS_SUFFIX));
    match fs::symlink_metadata(&original) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(context(
                &format!("check original of compressed backup {name}"),
                &error,
            ));
        }
    }
    if observed.mode() & 0o7777 != FILE_MODE {
        perm::set_mode(&source, &observed, FILE_MODE)
            .map_err(|error| context(&format!("repair compressed backup {name}"), &error.into()))?;
    }
    let target = archive.join(name);
    match fs::rename(&source, &target) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(context(&format!("move compressed backup {name}"), &error)),
    }
    let Some(moved) = regular_or_removed(&target)
        .map_err(|error| context(&format!("check moved compressed backup {name}"), &error))?
    else {
        return Ok(());
    };
    if !perm::same_file(&observed, &moved) {
        return Err(io::Error::other(format!(
            "compressed backup {name} changed while moving"
        )));
    }
    Ok(())
}

fn regular_or_removed(path: &Path) -> io::Result<Option<Metadata>> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if info.is_file() {
        return Ok(Some(info));
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn prune(plan: &Plan, archive: &Path, names: &Names, suffix: &str) -> io::Result<()> {
    let entries = match sorted_entries(archive) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut files: Vec<_> = entries
        .into_iter()
        .filter(|entry| !entry.kind.is_dir())
        .filter_map(|entry| names.parse(&entry.name, suffix).map(|at| (entry.name, at)))
        .collect();
    let cutoff = plan.cutoff();
    let limit = usize::try_from(plan.max_backups.get()).unwrap_or(usize::MAX);
    if files.len() > limit {
        files.select_nth_unstable_by_key(limit, |(_, at)| Reverse(*at));
    }
    let mut index = 0;
    files.retain(|(_, at)| {
        let remove = index >= limit || cutoff.is_some_and(|cutoff| *at < cutoff);
        index += 1;
        remove
    });
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);
    for (name, _) in files {
        match fs::remove_file(archive.join(&name)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(context(&format!("remove archived backup {name}"), &error)),
        }
    }
    Ok(())
}

fn context(action: &str, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{action}: {error}"))
}
