use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;

use rewind_core::games::PathKey;
use rewind_core::paths;
use rewind_library::{clips_to_move, move_clips};
use rewind_platform_windows::{disk_space, same_drive};
use slint::Weak;

use super::backfill::wait_while_gaming;
use super::toast;
use crate::ui::App;

/// Moves the clips that could not be saved in the clips folder to it, now that it is there.
pub fn bring_home(app: &Weak<App>, clips: &Path) {
    let app = app.clone();
    let clips = clips.to_owned();
    let spawned = thread::Builder::new()
        .name("clip-rescuer".to_owned())
        .spawn(move || {
            if let Some(left) = move_all(&paths::rescue_dirs(), &clips) {
                toast::elsewhere(&app, &left);
            }
        });
    if let Err(error) = spawned {
        tracing::warn!("cannot move the rescued clips: {error}");
    }
}

/// Returns a folder that still has clips.
fn move_all(rescue_dirs: &[PathBuf], clips: &Path) -> Option<PathBuf> {
    let mut left = None;
    let elsewhere = |dir: &&PathBuf| PathKey::new(dir) != PathKey::new(clips);
    for dir in rescue_dirs
        .iter()
        .filter(|dir| dir.is_dir())
        .filter(elsewhere)
    {
        match move_from(dir, clips) {
            Ok(true) => {
                let _ = fs::remove_dir(dir);
            }
            Ok(false) => {
                left.get_or_insert_with(|| dir.clone());
            }
            Err(error) => {
                tracing::warn!(dir = %dir.display(), "cannot move the rescued clips: {error}");
            }
        }
    }
    left
}

/// Says whether all clips have moved.
fn move_from(dir: &Path, clips: &Path) -> io::Result<bool> {
    let (count, bytes) = clips_to_move(dir, clips)?;
    if count == 0 {
        return Ok(true);
    }
    let fits = same_drive(dir, clips).unwrap_or(false) || disk_space(clips)?.free > bytes;
    if !fits {
        tracing::warn!(count, "no room for the rescued clips");
        return Ok(false);
    }
    let moved = move_clips(dir, clips, |_| {
        wait_while_gaming();
        true
    })?;
    tracing::info!(
        moved = moved.moved,
        left = moved.left,
        "rescued clips moved"
    );
    Ok(moved.left == 0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rescued_clips_move_to_their_game_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (rescue, clips) = (dir.path().join("rescue"), dir.path().join("clips"));
        fs::create_dir_all(rescue.join("Game")).unwrap();
        fs::create_dir_all(clips.join("Game")).unwrap();
        fs::write(rescue.join("Game/a.mp4"), "new").unwrap();
        fs::write(clips.join("Game/a.mp4"), "old").unwrap();
        let dirs = [rescue.clone(), dir.path().join("none")];
        assert_eq!(move_all(&dirs, &clips), None);
        assert_eq!(fs::read(clips.join("Game/a.mp4")).unwrap(), b"old");
        assert_eq!(fs::read(clips.join("Game/a (2).mp4")).unwrap(), b"new");
        assert!(!rescue.exists());
    }

    #[test]
    fn a_rescue_folder_that_became_the_clips_folder_stays() {
        let dir = tempfile::tempdir().unwrap();
        let rescue = dir.path().join("rescue");
        fs::create_dir_all(rescue.join("Game")).unwrap();
        fs::write(rescue.join("Game/a.mp4"), "clip").unwrap();
        assert_eq!(move_all(std::slice::from_ref(&rescue), &rescue), None);
        assert!(rescue.join("Game/a.mp4").exists());
    }
}
