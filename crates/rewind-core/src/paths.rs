use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::naming::CLIP_EXTENSION;

const APP_DIR: &str = "Rewind";
const RESCUE_DIR: &str = "Rewind rescued clips";
const CONFIG_FILE: &str = "config.toml";
const LOGS_DIR: &str = "logs";
const SHRINK_QUEUE_FILE: &str = "shrink-queue.toml";
const LIBRARY_FILE: &str = "library.sqlite";
const SEEN_VERSION_FILE: &str = "seen-version";
const THUMBNAILS_DIR: &str = "thumbnails";
const GAME_ICONS_DIR: &str = "game-icons";
const GAME_ICON_EXTENSION: &str = "png";
pub const GAME_ICON_SIZE: u16 = 32;

pub fn local_data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir)
}

pub(crate) fn app_data_dir() -> PathBuf {
    local_data_dir().join(APP_DIR)
}

pub fn config_file() -> PathBuf {
    app_data_dir().join(CONFIG_FILE)
}

pub fn logs_dir() -> PathBuf {
    app_data_dir().join(LOGS_DIR)
}

pub fn shrink_queue_file() -> PathBuf {
    app_data_dir().join(SHRINK_QUEUE_FILE)
}

pub fn library_file() -> PathBuf {
    app_data_dir().join(LIBRARY_FILE)
}

/// The last version whose changes were shown.
pub fn seen_version_file() -> PathBuf {
    app_data_dir().join(SEEN_VERSION_FILE)
}

pub fn thumbnails_dir() -> PathBuf {
    app_data_dir().join(THUMBNAILS_DIR)
}

/// The icon of the game whose clips are in `game_folder`.
pub fn game_icon_file(game_folder: &str) -> PathBuf {
    app_data_dir()
        .join(GAME_ICONS_DIR)
        .join(format!("{game_folder}.{GAME_ICON_EXTENSION}"))
}

pub fn default_output_dir() -> PathBuf {
    dirs::video_dir().map_or_else(
        || app_data_dir().join("Clips"),
        |videos| videos.join(APP_DIR),
    )
}

/// Where clips go, best place first, while they cannot be saved in the clips folder. Windows can
/// keep programs out of the videos folder, so there is one outside it too.
pub fn rescue_dirs() -> Vec<PathBuf> {
    [dirs::video_dir(), dirs::home_dir()]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(RESCUE_DIR))
        .collect()
}

/// Removes everything Rewind keeps for this user except the folders in `keep` and any
/// folder that holds a clip, so clips survive even inside the Rewind folder.
pub fn remove_user_data(keep: &[&Path]) -> io::Result<()> {
    remove_user_data_in(&app_data_dir(), keep)
}

fn remove_user_data_in(dir: &Path, keep: &[&Path]) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let keep: Vec<PathBuf> = keep.iter().filter_map(|k| k.canonicalize().ok()).collect();
    let mut result = Ok(());
    for entry in entries {
        result = result.and(remove_unless_kept(&entry?.path(), &keep));
    }
    result?;
    match std::fs::remove_dir(dir) {
        Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => Ok(()),
        other => other,
    }
}

fn remove_unless_kept(path: &Path, keep: &[PathBuf]) -> io::Result<()> {
    let canonical = path.canonicalize()?;
    if keep.iter().any(|kept| kept.starts_with(&canonical)) {
        return Ok(());
    }
    if path.is_dir() {
        if holds_clips(path) {
            return Ok(());
        }
        std::fs::remove_dir_all(path)
    } else if is_clip(path) {
        Ok(())
    } else {
        std::fs::remove_file(path)
    }
}

fn holds_clips(dir: &Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |entries| {
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                holds_clips(&path)
            } else {
                is_clip(&path)
            }
        })
    })
}

fn is_clip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(CLIP_EXTENSION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_user_data_leaves_nothing_but_clips() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(APP_DIR);
        std::fs::create_dir_all(dir.join(LOGS_DIR)).unwrap();
        std::fs::write(dir.join(CONFIG_FILE), "hotkey = \"F9\"").unwrap();
        std::fs::write(dir.join("library.db"), "").unwrap();
        std::fs::write(dir.join(LOGS_DIR).join("recorder.log"), "x").unwrap();
        let outside = base.path().join("Videos");
        remove_user_data_in(&dir, &[&outside]).unwrap();
        assert!(!dir.exists());

        let clips = dir.join("Clips").join("Mine");
        std::fs::create_dir_all(clips.join("Game")).unwrap();
        std::fs::write(clips.join("Game").join("clip.mp4"), "x").unwrap();
        std::fs::create_dir_all(dir.join("Clips").join("Other")).unwrap();
        std::fs::write(dir.join(CONFIG_FILE), "").unwrap();
        remove_user_data_in(&dir, &[&clips]).unwrap();
        assert!(clips.join("Game").join("clip.mp4").exists());
        assert!(!dir.join(CONFIG_FILE).exists());

        let old_clips = dir.join("Old");
        std::fs::create_dir_all(old_clips.join("Game")).unwrap();
        std::fs::write(old_clips.join("Game").join("CLIP.MP4"), "x").unwrap();
        std::fs::write(old_clips.join("notes.txt"), "x").unwrap();
        std::fs::write(dir.join("loose.mp4"), "x").unwrap();
        let other_case = PathBuf::from(clips.to_string_lossy().to_uppercase());
        remove_user_data_in(&dir, &[&other_case]).unwrap();
        assert!(old_clips.join("Game").join("CLIP.MP4").exists());
        assert!(dir.join("loose.mp4").exists());
        assert!(clips.join("Game").join("clip.mp4").exists());

        remove_user_data_in(&base.path().join("missing"), &[]).unwrap();
    }

    #[test]
    fn all_paths_are_absolute_and_inside_rewind_folders() {
        for path in [
            app_data_dir(),
            config_file(),
            logs_dir(),
            default_output_dir(),
        ] {
            assert!(path.is_absolute(), "{}", path.display());
            assert_eq!(
                path.iter().filter(|part| *part == APP_DIR).count(),
                1,
                "{}",
                path.display()
            );
        }
    }
}
