use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::naming::CLIP_EXTENSION;

const SHRINKING_SUFFIX: &str = ".shrinking";
const TRIMMING_SUFFIX: &str = ".trimming";
const SAVING_SUFFIX: &str = ".saving";
const MOVING_SUFFIX: &str = ".moving";
const REPLACED_SUFFIX: &str = ".replaced";

const STILL_BUSY: Duration = Duration::from_secs(60);

/// Where a clip is shrunk to before it replaces the original. The name does not end in `.mp4`,
/// so nothing mistakes it for a clip.
pub fn shrinking_path(clip: &Path) -> PathBuf {
    with_suffix(clip, SHRINKING_SUFFIX)
}

/// Where a part of a clip is written to before it becomes a clip itself.
pub fn trimming_path(clip: &Path) -> PathBuf {
    with_suffix(clip, TRIMMING_SUFFIX)
}

/// Where a clip is saved to before it gets its own name.
pub fn saving_path(clip: &Path) -> PathBuf {
    with_suffix(clip, SAVING_SUFFIX)
}

/// Where a clip is copied to on its way to another drive.
pub fn moving_path(clip: &Path) -> PathBuf {
    with_suffix(clip, MOVING_SUFFIX)
}

/// Where a clip stays while its smaller version takes its place.
pub fn replaced_path(clip: &Path) -> PathBuf {
    with_suffix(clip, REPLACED_SUFFIX)
}

/// The clip that a [`replaced_path`] belongs to.
pub fn replaced_clip(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?.strip_suffix(REPLACED_SUFFIX)?;
    (!name.is_empty()).then(|| path.with_file_name(name))
}

fn with_suffix(clip: &Path, suffix: &str) -> PathBuf {
    let mut name = clip.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    clip.with_file_name(name)
}

/// Half-written clips in the clips folder and its game folders, left by a crash. What was written
/// to a moment ago may still be going on.
pub fn leftover_files(clips_dir: &Path) -> Vec<PathBuf> {
    files_in(clips_dir, |path| is_unfinished(path) && is_left_alone(path))
}

/// Clips that were being replaced by their smaller version when Rewind stopped.
pub fn replaced_files(clips_dir: &Path) -> Vec<PathBuf> {
    files_in(clips_dir, |path| replaced_clip(path).is_some())
}

fn files_in(clips_dir: &Path, wanted: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![clips_dir.to_owned()];
    let mut depth = 0;
    while depth < 2 && !dirs.is_empty() {
        let mut next = Vec::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => next.push(path),
                    Ok(kind) if kind.is_file() && wanted(&path) => found.push(path),
                    _ => {}
                }
            }
        }
        dirs = next;
        depth += 1;
    }
    found
}

fn is_left_alone(path: &Path) -> bool {
    let modified = std::fs::metadata(path).and_then(|file| file.modified());
    modified.is_ok_and(|modified| {
        SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age > STILL_BUSY)
    })
}

fn is_unfinished(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [
                SHRINKING_SUFFIX,
                TRIMMING_SUFFIX,
                SAVING_SUFFIX,
                MOVING_SUFFIX,
            ]
            .iter()
            .filter_map(|suffix| name.strip_suffix(suffix))
            .any(|clip| {
                Path::new(clip)
                    .extension()
                    .is_some_and(|e| e == CLIP_EXTENSION)
            })
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_shrink_result_sits_next_to_the_clip() {
        let clip = Path::new(r"D:\Clips\Game\Game 2026-12-19 14-31-47.mp4");
        assert_eq!(
            shrinking_path(clip),
            Path::new(r"D:\Clips\Game\Game 2026-12-19 14-31-47.mp4.shrinking")
        );
    }

    fn left_behind(path: &Path) {
        let file = fs::File::create(path).unwrap();
        file.set_modified(SystemTime::now() - 2 * STILL_BUSY)
            .unwrap();
    }

    #[test]
    fn finds_leftovers_in_the_clips_folder_and_game_folders_only() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        let deeper = game.join("Old");
        fs::create_dir_all(&deeper).unwrap();
        let top = dir.path().join("a.mp4.shrinking");
        let inside = game.join("b.mp4.shrinking");
        let trimmed = trimming_path(&game.join("b.mp4"));
        let saved = saving_path(&game.join("e.mp4"));
        let moved = moving_path(&game.join("f.mp4"));
        for path in [&top, &inside, &trimmed, &saved, &moved] {
            left_behind(path);
        }
        left_behind(&game.join("download.zip.saving"));
        left_behind(&game.join("other.mp4.part"));
        fs::write(saving_path(&game.join("now.mp4")), b"x").unwrap();
        fs::write(game.join("b.mp4"), b"x").unwrap();
        left_behind(&game.join(".shrinking"));
        left_behind(&deeper.join("c.mp4.shrinking"));
        fs::create_dir(game.join("d.mp4.shrinking")).unwrap();

        let mut found = leftover_files(dir.path());
        let mut expected = vec![top, inside, trimmed, saved, moved];
        found.sort();
        expected.sort();
        assert_eq!(found, expected);
        assert!(leftover_files(&dir.path().join("missing")).is_empty());
    }
}
