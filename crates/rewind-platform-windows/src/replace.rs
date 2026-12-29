use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use rewind_core::place::rename_new;
use rewind_core::unfinished::{replaced_clip, replaced_path};
use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_REMOVE_REPLACED};
use windows::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
use windows::core::HSTRING;

#[derive(Debug, thiserror::Error)]
pub enum ReplaceError {
    #[error("another program has the file open")]
    InUse,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Puts `replacement` in place of `original` under the original's name, keeping its creation
/// and modification time. Fails with [`ReplaceError::InUse`] while any program has it open.
/// The original stays next to it as [`replaced_path`] until the new file is there, so a crash
/// never leaves nothing; [`finish_replacing`] cleans up after one.
pub fn replace_file(original: &Path, replacement: &Path) -> Result<(), ReplaceError> {
    let modified = {
        let exclusive = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(original)
            .map_err(in_use)?;
        exclusive.metadata()?.modified()?
    };
    let new = File::options().write(true).open(replacement)?;
    new.set_modified(modified)?;
    new.sync_all()?;
    drop(new);
    let backup = replaced_path(original);
    let replaced = unsafe {
        ReplaceFileW(
            &HSTRING::from(original),
            &HSTRING::from(replacement),
            &HSTRING::from(backup.as_path()),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            None,
            None,
        )
    }
    .map_err(|error| {
        let code = error.code();
        if code == ERROR_SHARING_VIOLATION.to_hresult()
            || code == ERROR_UNABLE_TO_REMOVE_REPLACED.to_hresult()
        {
            ReplaceError::InUse
        } else {
            ReplaceError::Io(io::Error::other(error))
        }
    });
    if let Err(error) = finish_replacing(&backup) {
        tracing::warn!(file = %backup.display(), "the original clip stays: {error}");
    }
    replaced
}

/// Puts the original at `backup` back when nothing took its place, and removes it otherwise.
pub fn finish_replacing(backup: &Path) -> io::Result<()> {
    let Some(clip) = replaced_clip(backup) else {
        return Ok(());
    };
    if !backup.try_exists()? {
        return Ok(());
    }
    if clip.try_exists()? {
        fs::remove_file(backup)
    } else {
        rename_new(backup, &clip)
    }
}

/// Another program, or another part of Rewind, has the file open.
pub fn is_in_use(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32)
}

fn in_use(error: io::Error) -> ReplaceError {
    if is_in_use(&error) {
        ReplaceError::InUse
    } else {
        ReplaceError::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    #[test]
    fn keeps_the_name_and_the_dates_of_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("clip.mp4");
        let replacement = dir.path().join("clip.mp4.shrinking");
        fs::write(&original, b"big original").unwrap();
        let old = SystemTime::now() - Duration::from_secs(86_400);
        File::options()
            .write(true)
            .open(&original)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let created = fs::metadata(&original).unwrap().created().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&replacement, b"small").unwrap();

        replace_file(&original, &replacement).unwrap();

        assert_eq!(fs::read(&original).unwrap(), b"small");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        let metadata = fs::metadata(&original).unwrap();
        assert_eq!(metadata.created().unwrap(), created);
        let drift = metadata
            .modified()
            .unwrap()
            .duration_since(old)
            .unwrap_or_default();
        assert!(drift < Duration::from_secs(1));
    }

    #[test]
    fn waits_while_a_player_has_the_clip_open() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("clip.mp4");
        let replacement = dir.path().join("clip.mp4.shrinking");
        fs::write(&original, b"original").unwrap();
        fs::write(&replacement, b"small").unwrap();
        let player = File::open(&original).unwrap();
        assert!(matches!(
            replace_file(&original, &replacement),
            Err(ReplaceError::InUse)
        ));
        drop(player);
        assert_eq!(fs::read(&original).unwrap(), b"original");
        replace_file(&original, &replacement).unwrap();
    }

    #[test]
    fn a_crash_while_replacing_never_loses_the_clip() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let backup = replaced_path(&clip);
        fs::write(&backup, b"original").unwrap();
        finish_replacing(&backup).unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"original");
        assert!(!backup.exists());

        fs::write(&backup, b"original").unwrap();
        fs::write(&clip, b"small").unwrap();
        finish_replacing(&backup).unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"small");
        assert!(!backup.exists());
        finish_replacing(&backup).unwrap();
    }

    #[test]
    fn a_missing_original_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let replacement = dir.path().join("x.shrinking");
        fs::write(&replacement, b"small").unwrap();
        assert!(matches!(
            replace_file(&dir.path().join("gone.mp4"), &replacement),
            Err(ReplaceError::Io(_))
        ));
        assert!(replacement.exists());
    }
}
