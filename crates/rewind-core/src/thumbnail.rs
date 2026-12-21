use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const POSTER_WIDTH: u32 = 640;
pub const POSTER_HEIGHT: u32 = 360;
pub const STRIP_FRAME_WIDTH: u32 = 320;
pub const STRIP_FRAME_HEIGHT: u32 = 180;
/// Frames in the hover preview, side by side in one image, spread evenly over the clip.
pub const STRIP_FRAMES: u32 = 10;

/// Pictures are written under a name ending in this first and renamed when complete.
pub const TEMPORARY_SUFFIX: &str = "part";
const EXTENSION: &str = "jpg";
const STRIP_SUFFIX: &str = "-strip";

/// The cached pictures of a clip. They are named after the clip's size and modified time,
/// which a rename or move keeps, so they follow the clip without being made again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnails {
    pub poster: PathBuf,
    pub strip: PathBuf,
}

impl Thumbnails {
    pub fn new(dir: &Path, size: u64, modified_ms: i64) -> Self {
        let key = key(size, modified_ms);
        Self {
            poster: dir.join(format!("{key}.{EXTENSION}")),
            strip: dir.join(format!("{key}{STRIP_SUFFIX}.{EXTENSION}")),
        }
    }

    pub fn of_clip(dir: &Path, clip: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(clip)?;
        Ok(Self::new(dir, metadata.len(), modified_ms(&metadata)))
    }

    pub fn exist(&self) -> bool {
        self.poster.is_file() && self.strip.is_file()
    }

    /// Hands the pictures to a clip whose file changed while what it shows did not, such as after shrinking.
    pub fn move_to(&self, target: &Self) -> io::Result<()> {
        if self == target {
            return Ok(());
        }
        fs::rename(&self.poster, &target.poster)?;
        fs::rename(&self.strip, &target.strip)
    }
}

pub fn modified_ms(metadata: &Metadata) -> i64 {
    millis(metadata.modified().ok())
}

pub fn millis(time: Option<SystemTime>) -> i64 {
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// Removes pictures of clips that are gone. Recent files stay, because a clip that was
/// just saved may not be in `clips` yet.
pub fn prune(
    dir: &Path,
    clips: impl IntoIterator<Item = (u64, i64)>,
    keep_newer_than: Duration,
) -> io::Result<usize> {
    let wanted: std::collections::HashSet<String> = clips
        .into_iter()
        .map(|(size, modified)| key(size, modified))
        .collect();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let leftover = name.ends_with(&format!(".{TEMPORARY_SUFFIX}"));
        let Some(stem) = name
            .split_once(&format!(".{EXTENSION}"))
            .map(|(stem, _)| stem)
        else {
            continue;
        };
        let clip_key = stem.strip_suffix(STRIP_SUFFIX).unwrap_or(stem);
        if !is_key(clip_key) || (wanted.contains(clip_key) && !leftover) {
            continue;
        }
        let recent = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_none_or(|age| age < keep_newer_than);
        if !recent && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn key(size: u64, modified_ms: i64) -> String {
    format!("{size:x}-{modified_ms:x}")
}

fn is_key(name: &str) -> bool {
    name.split_once('-').is_some_and(|(size, modified)| {
        u64::from_str_radix(size, 16).is_ok() && i64::from_str_radix(modified, 16).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_size_and_time() {
        let dir = Path::new("thumbs");
        let thumbnails = Thumbnails::new(dir, 255, 4096);
        assert_eq!(thumbnails.poster, dir.join("ff-1000.jpg"));
        assert_eq!(thumbnails.strip, dir.join("ff-1000-strip.jpg"));
        assert_ne!(thumbnails, Thumbnails::new(dir, 255, 4097));
    }

    #[test]
    fn a_renamed_clip_keeps_its_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("A.mp4");
        fs::write(&clip, b"clip").unwrap();
        let before = Thumbnails::of_clip(dir.path(), &clip).unwrap();
        let renamed = dir.path().join("B.mp4");
        fs::rename(&clip, &renamed).unwrap();
        assert_eq!(Thumbnails::of_clip(dir.path(), &renamed).unwrap(), before);
        assert!(!before.exist());
    }

    #[test]
    fn pictures_move_to_the_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let before = Thumbnails::new(dir.path(), 9, 9);
        let after = Thumbnails::new(dir.path(), 5, 10);
        fs::write(&before.poster, b"jpg").unwrap();
        fs::write(&before.strip, b"jpg").unwrap();
        before.move_to(&before).unwrap();
        before.move_to(&after).unwrap();
        assert!(after.exist() && !before.poster.exists());
        assert!(before.move_to(&after).is_err());
    }

    #[test]
    fn pruning_removes_only_old_pictures_of_gone_clips() {
        let dir = tempfile::tempdir().unwrap();
        let kept = Thumbnails::new(dir.path(), 1, 1);
        let gone = Thumbnails::new(dir.path(), 2, 2);
        let other = dir.path().join("notes.jpg");
        for file in [&kept.poster, &kept.strip, &gone.poster, &gone.strip, &other] {
            fs::write(file, b"jpg").unwrap();
        }
        assert_eq!(
            prune(dir.path(), [(1, 1)], Duration::from_secs(60)).unwrap(),
            0
        );
        assert_eq!(prune(dir.path(), [(1, 1)], Duration::ZERO).unwrap(), 2);
        assert!(kept.exist() && !gone.poster.exists() && !gone.strip.exists());
        assert!(other.exists());
        assert_eq!(
            prune(&dir.path().join("missing"), [], Duration::ZERO).unwrap(),
            0
        );
    }
}
