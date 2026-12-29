use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::ErrorCode;

use crate::index::Index;

/// What became of the index when its file turned out to be damaged or gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// The backup took its place, so the favorites are still there.
    Restored,
    StartedOver,
}

/// Opens the index. Only a file that is really damaged is replaced: one that cannot be
/// opened right now, such as while another program uses it, gives an error.
pub fn open(file: &Path) -> rusqlite::Result<(Index, Option<Repair>)> {
    let filled = is_filled(file);
    if filled {
        match open_checked(file) {
            Err(error) if is_damage(&error) => {
                tracing::warn!("the library index is damaged: {error}")
            }
            opened => return opened.map(|index| (index, None)),
        }
    }
    remove(file);
    if fs::copy(backup_file(file), file).is_ok() {
        match open_checked(file) {
            Ok(index) => return Ok((index, Some(Repair::Restored))),
            Err(error) => tracing::warn!("cannot use the backup of the library index: {error}"),
        }
    }
    remove(file);
    let index = open_checked(file)?;
    Ok((index, filled.then_some(Repair::StartedOver)))
}

pub fn save(index: &Index, file: &Path) {
    let backup = backup_file(file);
    let fresh = with_suffix(&backup, ".new");
    let saved = remove_if_there(&fresh)
        .map_err(|error| error.to_string())
        .and_then(|()| index.copy_to(&fresh).map_err(|error| error.to_string()))
        .and_then(|()| fs::rename(&fresh, &backup).map_err(|error| error.to_string()));
    if let Err(error) = saved {
        tracing::warn!("cannot back up the library index: {error}");
    }
}

pub fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// A power cut can leave an empty file, which would pass for a new index.
fn is_filled(file: &Path) -> bool {
    match fs::metadata(file) {
        Ok(metadata) => metadata.len() > 0,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

fn open_checked(file: &Path) -> rusqlite::Result<Index> {
    let index = Index::open(file)?;
    index.check()?;
    Ok(index)
}

fn backup_file(file: &Path) -> PathBuf {
    with_suffix(file, ".backup")
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn remove(file: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        if let Err(error) = remove_if_there(&with_suffix(file, suffix)) {
            tracing::warn!("cannot remove the damaged library index: {error}");
        }
    }
}

fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
