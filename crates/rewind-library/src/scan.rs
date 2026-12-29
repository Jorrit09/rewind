use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use rewind_core::naming::CLIP_EXTENSION;
use rewind_core::thumbnail::{millis, modified_ms};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskClip {
    pub game: Option<String>,
    pub name: String,
    pub size: u64,
    pub modified_ms: i64,
    pub recorded_ms: i64,
}

pub struct Scan {
    /// Keyed by the path relative to the clips folder, with `/` between folder and file.
    pub clips: HashMap<String, DiskClip>,
    /// Game folders that could not be read: their clips are neither added nor removed.
    pub unreadable: Vec<String>,
}

/// Lists the clips in the clips folder and in its game folders, one level deep.
pub fn scan(root: &Path) -> io::Result<Scan> {
    let mut scan = Scan {
        clips: HashMap::new(),
        unreadable: Vec::new(),
    };
    let mut folders = Vec::new();
    for entry in fs::read_dir(root)? {
        let Ok(entry) = entry else { continue };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if kind.is_dir() {
            folders.push((name, entry.path()));
        } else if kind.is_file() {
            add(&mut scan, None, &name, entry.metadata());
        }
    }
    for (game, folder) in folders {
        let Ok(entries) = fs::read_dir(&folder) else {
            scan.unreadable.push(game);
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                add(&mut scan, Some(&game), name, entry.metadata());
            }
        }
    }
    Ok(scan)
}

pub fn relative_path(game: Option<&str>, file_name: &str) -> String {
    match game {
        Some(game) => format!("{game}/{file_name}"),
        None => file_name.to_owned(),
    }
}

pub fn full_path(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_owned(), |path, part| path.join(part))
}

pub fn clip_name(file_name: &str) -> Option<&str> {
    let (stem, extension) = file_name.rsplit_once('.')?;
    (extension.eq_ignore_ascii_case(CLIP_EXTENSION) && !stem.is_empty()).then_some(stem)
}

/// Copying a clip makes it look created today, but keeps when it was last changed.
/// A time of 0 is unknown.
fn oldest(created_ms: i64, modified_ms: i64) -> i64 {
    match (created_ms, modified_ms) {
        (0, known) | (known, 0) => known,
        (created, modified) => created.min(modified),
    }
}

fn add(scan: &mut Scan, game: Option<&str>, file_name: &str, metadata: io::Result<Metadata>) {
    let Some(name) = clip_name(file_name) else {
        return;
    };
    let Ok(metadata) = metadata else { return };
    let modified_ms = modified_ms(&metadata);
    let recorded_ms = oldest(millis(metadata.created().ok()), modified_ms);
    scan.clips.insert(
        relative_path(game, file_name),
        DiskClip {
            game: game.map(str::to_owned),
            name: name.to_owned(),
            size: metadata.len(),
            modified_ms,
            recorded_ms,
        },
    );
}
