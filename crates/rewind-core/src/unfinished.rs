use std::ffi::OsString;
use std::path::{Path, PathBuf};

const SHRINKING_SUFFIX: &str = ".shrinking";
const TRIMMING_SUFFIX: &str = ".trimming";

/// Where a clip is shrunk to before it replaces the original. The name does not end in `.mp4`,
/// so nothing mistakes it for a clip.
pub fn shrinking_path(clip: &Path) -> PathBuf {
    with_suffix(clip, SHRINKING_SUFFIX)
}

/// Where a part of a clip is written to before it becomes a clip itself.
pub fn trimming_path(clip: &Path) -> PathBuf {
    with_suffix(clip, TRIMMING_SUFFIX)
}

fn with_suffix(clip: &Path, suffix: &str) -> PathBuf {
    let mut name = clip.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    clip.with_file_name(name)
}

/// Half-written clips in the clips folder and its game folders, left by a crash.
pub fn leftover_files(clips_dir: &Path) -> Vec<PathBuf> {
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
                    Ok(kind) if kind.is_file() && is_unfinished(&path) => found.push(path),
                    _ => {}
                }
            }
        }
        dirs = next;
        depth += 1;
    }
    found
}

fn is_unfinished(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [SHRINKING_SUFFIX, TRIMMING_SUFFIX]
                .iter()
                .any(|suffix| name.ends_with(suffix) && name.len() > suffix.len())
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

    #[test]
    fn finds_leftovers_in_the_clips_folder_and_game_folders_only() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        let deeper = game.join("Old");
        fs::create_dir_all(&deeper).unwrap();
        let top = dir.path().join("a.mp4.shrinking");
        let inside = game.join("b.mp4.shrinking");
        let trimmed = trimming_path(&game.join("b.mp4"));
        for path in [&top, &inside, &trimmed] {
            fs::write(path, b"x").unwrap();
        }
        fs::write(game.join("b.mp4"), b"x").unwrap();
        fs::write(game.join(".shrinking"), b"x").unwrap();
        fs::write(deeper.join("c.mp4.shrinking"), b"x").unwrap();
        fs::create_dir(game.join("d.mp4.shrinking")).unwrap();

        let mut found = leftover_files(dir.path());
        let mut expected = vec![top, inside, trimmed];
        found.sort();
        expected.sort();
        assert_eq!(found, expected);
        assert!(leftover_files(&dir.path().join("missing")).is_empty());
    }
}
