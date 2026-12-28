use std::fs::{self, File, FileTimes};
use std::io;
use std::path::{Path, PathBuf};

use rewind_core::games::{PathKey, is_inside};
use rewind_core::naming::CLIP_EXTENSION;

use crate::library::{MAX_NAME_NUMBER, numbered};
use crate::scan::{DiskClip, full_path, relative_path, scan};

/// A clip on its way to another drive has this added to its name until it is complete.
const MOVING_EXTENSION: &str = "moving";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MoveProgress {
    pub clips: usize,
    pub all_clips: usize,
    pub bytes: u64,
    pub all_bytes: u64,
}

#[derive(Debug, Default)]
pub struct Moved {
    pub moved: usize,
    /// Clips that are still in the old folder.
    pub left: usize,
    /// Why the first of them is.
    pub problem: Option<io::Error>,
}

/// The number of clips that would move from one clips folder to another, and their size.
pub fn clips_to_move(from: &Path, to: &Path) -> io::Result<(usize, u64)> {
    let clips = listed(from, to)?;
    Ok((clips.len(), clips.iter().map(|(_, clip)| clip.size).sum()))
}

/// Moves all clips to another clips folder, each into the same game folder. Never replaces
/// a file: a clip whose name is taken gets a number. `go_on` hears how far it is before every
/// clip and stops the move by returning false.
pub fn move_clips(
    from: &Path,
    to: &Path,
    mut go_on: impl FnMut(MoveProgress) -> bool,
) -> io::Result<Moved> {
    let clips = listed(from, to)?;
    let mut progress = MoveProgress {
        all_clips: clips.len(),
        all_bytes: clips.iter().map(|(_, clip)| clip.size).sum(),
        ..MoveProgress::default()
    };
    let mut result = Moved::default();
    for (relative, clip) in &clips {
        if !go_on(progress) {
            break;
        }
        match move_clip(&full_path(from, relative), to, clip) {
            Ok(()) => result.moved += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(clip = relative, "cannot move the clip: {error}");
                let full = error.kind() == io::ErrorKind::StorageFull;
                result.problem.get_or_insert(error);
                if full {
                    break;
                }
            }
        }
        progress.clips += 1;
        progress.bytes += clip.size;
    }
    remove_empty_folders(from, &clips);
    result.left = listed(from, to)?.len();
    Ok(result)
}

/// Moves a file without ever replacing another one, also to another drive.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => return remove_original(from, to),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    // Other drives and drives without hard links, such as most USB sticks.
    if to.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    match fs::rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_over(from, to),
        result => result,
    }
}

fn copy_over(from: &Path, to: &Path) -> io::Result<()> {
    let mut unfinished = to.as_os_str().to_owned();
    unfinished.push(".");
    unfinished.push(MOVING_EXTENSION);
    let unfinished = PathBuf::from(unfinished);
    let copied = copy_complete(from, &unfinished).and_then(|()| fs::rename(&unfinished, to));
    if let Err(error) = copied {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    remove_original(from, to)
}

fn copy_complete(from: &Path, to: &Path) -> io::Result<()> {
    let original = fs::metadata(from)?;
    let copied = fs::copy(from, to)?;
    if copied != original.len() || fs::metadata(from)?.len() != copied {
        return Err(io::Error::other("the clip changed while it was copied"));
    }
    let file = File::options().write(true).open(to)?;
    file.set_times(times(&original)?)?;
    file.sync_all()
}

/// Makes `to` as old as `from`, so it belongs to the same day.
pub fn copy_times(from: &Path, to: &Path) -> io::Result<()> {
    let times = times(&fs::metadata(from)?)?;
    File::options().write(true).open(to)?.set_times(times)
}

/// Moves a new version of `clip` into its folder under the first free number behind its name.
pub fn place_next_to(clip: &Path, file: &Path) -> io::Result<PathBuf> {
    let name = clip.file_stem().unwrap_or_default().to_string_lossy();
    let name = without_number(&name);
    for number in 2..=MAX_NAME_NUMBER {
        let target = clip.with_file_name(format!("{}.{CLIP_EXTENSION}", numbered(name, number)));
        match move_file(file, &target) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result.map(|()| target),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn without_number(name: &str) -> &str {
    name.strip_suffix(')')
        .and_then(|name| name.rsplit_once(" ("))
        .filter(|(name, number)| {
            !name.is_empty() && number.parse::<u32>().is_ok_and(|number| number > 1)
        })
        .map_or(name, |(name, _)| name)
}

fn times(original: &fs::Metadata) -> io::Result<FileTimes> {
    let times = FileTimes::new().set_modified(original.modified()?);
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(original.created()?)
    };
    Ok(times)
}

/// Finishes a move. When the original cannot go, the new file goes, so there is still one.
fn remove_original(from: &Path, to: &Path) -> io::Result<()> {
    fs::remove_file(from).inspect_err(|_| {
        if from.exists() {
            let _ = fs::remove_file(to);
        }
    })
}

fn move_clip(clip: &Path, to: &Path, info: &DiskClip) -> io::Result<()> {
    let game = info.game.as_deref();
    let folder = game.map_or_else(|| to.to_owned(), |game| to.join(game));
    fs::create_dir_all(&folder)?;
    for number in 1..=MAX_NAME_NUMBER {
        let file_name = format!("{}.{CLIP_EXTENSION}", numbered(&info.name, number));
        match move_file(clip, &full_path(to, &relative_path(game, &file_name))) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// The clips in `from` that are not in `to` already, which can be one of its folders.
fn listed(from: &Path, to: &Path) -> io::Result<Vec<(String, DiskClip)>> {
    let to = PathKey::new(to);
    let nested = is_inside(&to, &PathKey::new(from));
    let mut clips: Vec<_> = scan(from)?
        .clips
        .into_iter()
        .filter(|(path, _)| !nested || !is_inside(&PathKey::new(&full_path(from, path)), &to))
        .collect();
    clips.sort_by_key(|(_, clip)| std::cmp::Reverse(clip.recorded_ms));
    Ok(clips)
}

fn remove_empty_folders(root: &Path, clips: &[(String, DiskClip)]) {
    let mut games: Vec<&str> = clips
        .iter()
        .filter_map(|(_, c)| c.game.as_deref())
        .collect();
    games.sort_unstable();
    games.dedup();
    for game in games {
        let _ = fs::remove_dir(root.join(game));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    fn write(path: PathBuf, text: &str) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn clips_move_to_the_same_game_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("old"), dir.path().join("new"));
        write(from.join("Game/a.mp4"), "a");
        write(from.join("Other/b.mp4"), "bb");
        write(from.join("Other/notes.txt"), "mine");
        write(from.join("loose.mp4"), "c");
        write(to.join("Game/a.mp4"), "already here");
        assert_eq!(clips_to_move(&from, &to).unwrap(), (3, 4));

        let mut steps = Vec::new();
        let moved = move_clips(&from, &to, |progress| {
            steps.push(progress.clips);
            assert_eq!((progress.all_clips, progress.all_bytes), (3, 4));
            true
        })
        .unwrap();
        assert_eq!((moved.moved, moved.left), (3, 0));
        assert!(moved.problem.is_none());
        assert_eq!(steps, [0, 1, 2]);
        assert_eq!(read(to.join("Game/a.mp4")), "already here");
        assert_eq!(read(to.join("Game/a (2).mp4")), "a");
        assert_eq!(read(to.join("Other/b.mp4")), "bb");
        assert_eq!(read(to.join("loose.mp4")), "c");
        assert!(!from.join("Game").exists());
        assert_eq!(read(from.join("Other/notes.txt")), "mine");
    }

    #[test]
    fn a_stopped_move_leaves_the_rest_and_can_go_on_later() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("old"), dir.path().join("new"));
        for name in ["a", "b", "c"] {
            write(from.join(format!("Game/{name}.mp4")), name);
        }
        let moved = move_clips(&from, &to, |progress| progress.clips < 1).unwrap();
        assert_eq!((moved.moved, moved.left), (1, 2));
        let moved = move_clips(&from, &to, |_| true).unwrap();
        assert_eq!((moved.moved, moved.left), (2, 0));
    }

    #[test]
    fn a_new_version_gets_the_next_number_and_the_same_day() {
        let dir = tempfile::tempdir().unwrap();
        let clip = write(dir.path().join("Goal.mp4"), "clip");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::options()
            .write(true)
            .open(&clip)
            .unwrap()
            .set_modified(then)
            .unwrap();
        for (of, expected) in [
            ("Goal", "Goal (2).mp4"),
            ("Goal", "Goal (3).mp4"),
            ("Goal (2)", "Goal (4).mp4"),
            ("Goal (best)", "Goal (best) (2).mp4"),
            ("(2)", "(2) (2).mp4"),
        ] {
            let file = write(dir.path().join("part.trimming"), "part");
            copy_times(&clip, &file).unwrap();
            let of = dir.path().join(format!("{of}.mp4"));
            let placed = place_next_to(&of, &file).unwrap();
            assert_eq!(placed, dir.path().join(expected));
            assert_eq!(fs::metadata(&placed).unwrap().modified().unwrap(), then);
            assert!(!file.exists());
        }
        assert_eq!(read(clip), "clip");
    }

    #[test]
    fn folders_inside_each_other_work() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("Clips");
        let inner = outer.join("Rewind");
        write(outer.join("Game/a.mp4"), "a");
        write(inner.join("mine.mp4"), "m");
        let moved = move_clips(&outer, &inner, |_| true).unwrap();
        assert_eq!((moved.moved, moved.left), (1, 0));
        assert_eq!(read(inner.join("Game/a.mp4")), "a");
        assert_eq!(read(inner.join("mine.mp4")), "m");

        let moved = move_clips(&inner, &outer, |_| true).unwrap();
        assert_eq!((moved.moved, moved.left), (2, 0));
        assert_eq!(read(outer.join("Game/a.mp4")), "a");
    }

    #[test]
    fn a_missing_old_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        assert!(move_clips(&gone, dir.path(), |_| true).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_clip_that_is_in_use_stays_where_it_is() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("old"), dir.path().join("new"));
        let busy = write(from.join("Game/busy.mp4"), "busy");
        write(from.join("Game/free.mp4"), "free");
        let open = File::options()
            .read(true)
            .share_mode(1)
            .open(&busy)
            .unwrap();
        let moved = move_clips(&from, &to, |_| true).unwrap();
        assert_eq!((moved.moved, moved.left), (1, 1));
        assert!(moved.problem.is_some());
        drop(open);
        assert_eq!(read(busy), "busy");
        assert!(!to.join("Game/busy.mp4").exists());
    }

    #[test]
    fn a_copy_to_another_drive_keeps_its_times() {
        let dir = tempfile::tempdir().unwrap();
        let from = write(dir.path().join("a.mp4"), "clip");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let times = FileTimes::new().set_modified(then);
        File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_times(times)
            .unwrap();
        let created = fs::metadata(&from).unwrap().created().ok();
        let to = dir.path().join("b.mp4");
        copy_over(&from, &to).unwrap();
        assert!(!from.exists());
        let copy = fs::metadata(&to).unwrap();
        assert_eq!(copy.modified().unwrap(), then);
        #[cfg(windows)]
        assert_eq!(copy.created().ok(), created);
        #[cfg(not(windows))]
        let _ = created;
        assert_eq!(read(to), "clip");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
