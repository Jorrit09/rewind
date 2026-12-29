use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

use crate::place::write_whole;
use serde::{Deserialize, Serialize};

pub const MAX_ATTEMPTS: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    #[serde(default)]
    attempts: u8,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct QueueFile {
    #[serde(default)]
    clip: Vec<Entry>,
    #[serde(default)]
    moved: Vec<MovedFolder>,
}

/// A clips folder that was changed to another one.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MovedFolder {
    from: PathBuf,
    to: PathBuf,
}

/// Clips waiting to be shrunk, oldest first, kept in a file so the queue survives
/// restarts, crashes and updates.
#[derive(Debug)]
pub struct ShrinkQueue {
    file: PathBuf,
    entries: Vec<Entry>,
    /// Oldest first, kept until every waiting clip is done.
    moved: Vec<MovedFolder>,
}

impl ShrinkQueue {
    /// Reads the queue; a missing or unreadable file gives an empty queue.
    pub fn load(file: &Path) -> Self {
        let read = std::fs::read_to_string(file).or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                return Err(error);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            std::fs::read_to_string(file)
        });
        let queue = match read {
            Ok(text) => match toml::from_str::<QueueFile>(&text) {
                Ok(queue) => queue,
                Err(error) => {
                    tracing::warn!(file = %file.display(), "starting with an empty shrink queue: {error}");
                    QueueFile::default()
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => QueueFile::default(),
            Err(error) => {
                tracing::warn!(file = %file.display(), "cannot read the shrink queue: {error}");
                QueueFile::default()
            }
        };
        Self {
            file: file.to_owned(),
            entries: queue.clip,
            moved: queue.moved,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn add(&mut self, clip: &Path) -> io::Result<()> {
        if self.position(clip).is_some() {
            return Ok(());
        }
        self.entries.push(Entry {
            path: clip.to_owned(),
            attempts: 0,
        });
        self.save()
    }

    /// Clips that are no longer in `from` are looked for in `to` from now on.
    pub fn folder_changed(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        self.moved.push(MovedFolder {
            from: from.to_owned(),
            to: to.to_owned(),
        });
        self.save()
    }

    /// The oldest clip that still exists; clips that were renamed or deleted leave the queue,
    /// but not clips on a drive that is away.
    pub fn next(&mut self, exists: impl Fn(&Path) -> bool) -> io::Result<Option<PathBuf>> {
        let before = self.entries.clone();
        let moved = &self.moved;
        // Looking for a network drive that is away takes long, so each is looked for once.
        let away = RefCell::new(Vec::<PathBuf>::new());
        let exists = |path: &Path| {
            !away.borrow().iter().any(|drive| path.starts_with(drive)) && exists(path)
        };
        self.entries.retain_mut(|entry| {
            if exists(&entry.path) {
                return true;
            }
            let mut path = entry.path.clone();
            for MovedFolder { from, to } in moved {
                if let Ok(inside) = path.strip_prefix(from) {
                    path = to.join(inside);
                    if exists(&path) {
                        entry.path = path;
                        return true;
                    }
                }
            }
            let drive = path.ancestors().last().filter(|drive| !exists(drive));
            away.borrow_mut().extend(drive.map(Path::to_owned));
            drive.is_some()
        });
        if self.entries != before {
            self.save()?;
        }
        let here = self.entries.iter().find(|entry| exists(&entry.path));
        Ok(here.map(|entry| entry.path.clone()))
    }

    pub fn finished(&mut self, clip: &Path) -> io::Result<()> {
        if let Some(index) = self.position(clip) {
            self.entries.remove(index);
            self.save()?;
        }
        Ok(())
    }

    /// Counts a failed attempt and moves the clip to the back; after [`MAX_ATTEMPTS`] it leaves
    /// the queue. Returns whether it was given up.
    pub fn failed(&mut self, clip: &Path) -> io::Result<bool> {
        let Some(index) = self.position(clip) else {
            return Ok(false);
        };
        let mut entry = self.entries.remove(index);
        entry.attempts = entry.attempts.saturating_add(1);
        let given_up = entry.attempts >= MAX_ATTEMPTS;
        if !given_up {
            self.entries.push(entry);
        }
        self.save()?;
        Ok(given_up)
    }

    fn position(&self, clip: &Path) -> Option<usize> {
        let key = path_key(clip);
        self.entries
            .iter()
            .position(|entry| path_key(&entry.path) == key)
    }

    fn save(&mut self) -> io::Result<()> {
        if self.entries.is_empty() {
            self.moved.clear();
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let queue = QueueFile {
            clip: self.entries.clone(),
            moved: self.moved.clone(),
        };
        let text = toml::to_string(&queue).map_err(io::Error::other)?;
        write_whole(&self.file, text.as_bytes())
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn clip(name: &str) -> PathBuf {
        PathBuf::from(format!(r"D:\Clips\Game\{name}.mp4"))
    }

    fn is_drive(path: &Path) -> bool {
        path.parent().is_none()
    }

    fn queue_in(dir: &Path) -> (PathBuf, ShrinkQueue) {
        let file = dir.join("Rewind").join("shrink-queue.toml");
        let queue = ShrinkQueue::load(&file);
        (file, queue)
    }

    #[test]
    fn keeps_clips_oldest_first_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        assert!(queue.is_empty());
        queue.add(&clip("a")).unwrap();
        queue.add(&clip("b")).unwrap();
        queue.add(&clip("A")).unwrap();
        assert_eq!(queue.len(), 2);

        let mut reloaded = ShrinkQueue::load(&file);
        assert_eq!(reloaded.next(|_| true).unwrap(), Some(clip("a")));
        reloaded.finished(&clip("a")).unwrap();
        assert_eq!(
            ShrinkQueue::load(&file).next(|_| true).unwrap(),
            Some(clip("b"))
        );
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn clips_that_are_gone_leave_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        queue.add(&clip("a")).unwrap();
        queue.add(&clip("b")).unwrap();
        assert_eq!(
            queue.next(|p| is_drive(p) || p == clip("b")).unwrap(),
            Some(clip("b"))
        );
        assert_eq!(ShrinkQueue::load(&file).len(), 1);
        assert_eq!(queue.next(is_drive).unwrap(), None);
        assert!(queue.is_empty());
    }

    #[test]
    fn clips_wait_for_a_drive_that_is_away() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        let here = PathBuf::from(r"E:\Clips\Game\here.mp4");
        queue.add(&clip("a")).unwrap();
        queue.add(&here).unwrap();
        assert_eq!(queue.next(|p| p == here).unwrap(), Some(here.clone()));
        queue.finished(&here).unwrap();
        assert_eq!(queue.next(|_| false).unwrap(), None);
        assert_eq!(
            ShrinkQueue::load(&file).next(|_| true).unwrap(),
            Some(clip("a"))
        );
    }

    #[test]
    fn gives_up_after_three_failures_and_tries_others_in_between() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        queue.add(&clip("a")).unwrap();
        queue.add(&clip("b")).unwrap();
        assert!(!queue.failed(&clip("a")).unwrap());
        assert_eq!(queue.next(|_| true).unwrap(), Some(clip("b")));
        queue.finished(&clip("b")).unwrap();
        assert!(!ShrinkQueue::load(&file).failed(&clip("a")).unwrap());
        let mut queue = ShrinkQueue::load(&file);
        assert!(queue.failed(&clip("a")).unwrap());
        assert!(queue.is_empty());
        assert!(!queue.failed(&clip("missing")).unwrap());
    }

    #[test]
    fn a_damaged_queue_file_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shrink-queue.toml");
        fs::write(&file, "clip = 5\n[[[").unwrap();
        let mut queue = ShrinkQueue::load(&file);
        assert!(queue.is_empty());
        queue.add(&clip("a")).unwrap();
        assert_eq!(ShrinkQueue::load(&file).len(), 1);
    }

    #[test]
    fn odd_paths_survive_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        let odd = PathBuf::from(r#"D:\Clips\Ünïcode "quoted" 'game'\clip [1].mp4"#);
        queue.add(&odd).unwrap();
        assert_eq!(ShrinkQueue::load(&file).next(|_| true).unwrap(), Some(odd));
    }

    #[test]
    fn clips_follow_a_changed_clips_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut queue) = queue_in(dir.path());
        queue.add(&clip("a")).unwrap();
        queue.add(&clip("b")).unwrap();
        let (old, new) = (Path::new(r"D:\Clips"), Path::new(r"E:\New"));
        queue.folder_changed(old, new).unwrap();
        let mut queue = ShrinkQueue::load(&file);
        queue.folder_changed(new, Path::new(r"F:\Newer")).unwrap();
        let moved = PathBuf::from(r"F:\Newer\Game\a.mp4");
        assert_eq!(
            queue.next(|p| p == moved || p == clip("b")).unwrap(),
            Some(moved.clone())
        );
        assert_eq!(queue.len(), 2);
        assert_eq!(
            ShrinkQueue::load(&file).next(|_| true).unwrap(),
            Some(moved.clone())
        );
        queue.finished(&moved).unwrap();
        queue.finished(&clip("b")).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("Clips"));
    }
}
