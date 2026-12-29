use std::io;
use std::path::Path;

use rewind_library::{Library, move_file};
use rewind_platform_windows::{Trashed, move_to_trash};

/// The clips moved to the Recycle Bin since the window opened, so each can be put back.
#[derive(Default)]
pub struct Trash {
    clips: Vec<TrashedClip>,
}

struct TrashedClip {
    file: Trashed,
    favorite: bool,
    /// A trimmed version took its place.
    replaced: bool,
}

impl Trash {
    pub fn add(&mut self, library: Option<&Library>, clip: &Path) -> io::Result<()> {
        self.remember(library, clip, false)?;
        if let Some(Err(error)) = library.map(|library| library.forget(clip)) {
            tracing::warn!(clip = %clip.display(), "cannot forget the clip: {error}");
        }
        Ok(())
    }

    /// Puts `file` in the place of a clip, which goes to the Recycle Bin.
    pub fn replace(
        &mut self,
        library: Option<&Library>,
        clip: &Path,
        file: &Path,
    ) -> io::Result<()> {
        self.remember(library, clip, true)?;
        move_file(file, clip).inspect_err(|_| {
            if let Some(original) = self.clips.pop()
                && let Err(error) = original.file.restore()
            {
                tracing::error!(clip = %clip.display(), "the original stays in the Recycle Bin: {error}");
            }
        })
    }

    fn remember(
        &mut self,
        library: Option<&Library>,
        clip: &Path,
        replaced: bool,
    ) -> io::Result<()> {
        let favorite = library
            .and_then(|library| library.get(clip).ok().flatten())
            .is_some_and(|clip| clip.favorite);
        let file = move_to_trash(clip)?;
        self.clips.push(TrashedClip {
            file,
            favorite,
            replaced,
        });
        Ok(())
    }

    /// Puts a clip back; nothing happens when it never reached the Recycle Bin.
    pub fn restore(&mut self, library: Option<&mut Library>, clip: &Path) -> io::Result<()> {
        let Some(index) = self
            .clips
            .iter()
            .rposition(|trashed| trashed.file.original() == clip)
        else {
            return Ok(());
        };
        let newer = if self.clips[index].replaced && clip.exists() {
            Some(move_to_trash(clip)?)
        } else {
            None
        };
        if let Err(error) = self.clips[index].file.restore() {
            if let Some(newer) = newer {
                newer.restore()?;
            }
            return Err(error);
        }
        let trashed = self.clips.remove(index);
        if let (true, Some(library)) = (trashed.favorite, library)
            && let Err(error) = library
                .refresh()
                .and_then(|_| library.set_favorite(clip, true))
        {
            tracing::warn!(clip = %clip.display(), "cannot make the clip a favorite again: {error}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use rewind_library::Filter;

    use super::*;

    #[test]
    fn a_restored_clip_is_a_favorite_again() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        fs::write(&clip, b"video").unwrap();
        let mut library = Library::in_memory(dir.path()).unwrap();
        library.refresh().unwrap();
        library.set_favorite(&clip, true).unwrap();

        let mut trash = Trash::default();
        trash.add(Some(&library), &clip).unwrap();
        library.refresh().unwrap();
        assert!(library.clips(&Filter::All).unwrap().is_empty());

        trash.restore(Some(&mut library), &clip).unwrap();
        assert!(library.get(&clip).unwrap().unwrap().favorite);
        trash.restore(Some(&mut library), &clip).unwrap();
    }

    #[test]
    fn a_replaced_clip_comes_back_and_stays_a_favorite() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let part = dir.path().join("clip.mp4.trimming");
        fs::write(&clip, b"the whole video").unwrap();
        fs::write(&part, b"a part").unwrap();
        let mut library = Library::in_memory(dir.path()).unwrap();
        library.refresh().unwrap();
        library.set_favorite(&clip, true).unwrap();

        let mut trash = Trash::default();
        trash.replace(Some(&library), &clip, &part).unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"a part");
        library.refresh().unwrap();
        assert!(library.get(&clip).unwrap().unwrap().favorite);

        trash.restore(Some(&mut library), &clip).unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"the whole video");
        assert!(library.get(&clip).unwrap().unwrap().favorite);
    }

    #[test]
    fn a_clip_stays_when_its_new_version_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        fs::write(&clip, b"video").unwrap();
        let mut trash = Trash::default();
        let gone = dir.path().join("gone.trimming");
        assert!(trash.replace(None, &clip, &gone).is_err());
        assert_eq!(fs::read(&clip).unwrap(), b"video");
        assert!(trash.restore(None, &clip).is_ok());
        assert_eq!(fs::read(&clip).unwrap(), b"video");
    }

    #[test]
    fn a_missing_clip_is_not_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("gone.mp4");
        let mut trash = Trash::default();
        assert!(trash.add(None, &clip).is_err());
        assert!(trash.restore(None, &clip).is_ok());
    }
}
