use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::thread;

use rewind_core::naming::{CLIP_EXTENSION, MAX_NAME_NUMBER, numbered, safe_name};

use crate::backup::{self, Repair};
use crate::clip::{Changes, Clip, Filter, GameSummary, Totals, VideoInfo};
use crate::index::{self, Entry, Index, Stored};
use crate::moving::move_file;
use crate::probe::probe;
use crate::scan::{DiskClip, Scan, clip_name, full_path, relative_path, scan};

const MAX_PROBE_THREADS: usize = 8;
const RETRY_NEXT_TIME: i64 = -1;

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("the clips folder {0} is not there")]
    RootMissing(PathBuf),
    #[error("{0} is not a clip in the library")]
    NotInLibrary(PathBuf),
    #[error("a clip named {0} already exists")]
    NameTaken(String),
    #[error("cannot read the clips folder: {0}")]
    Io(#[from] io::Error),
    #[error("library index: {0}")]
    Database(#[from] rusqlite::Error),
}

impl LibraryError {
    /// The index file itself is damaged; opening it again repairs it.
    pub fn is_damage(&self) -> bool {
        matches!(self, Self::Database(error) if backup::is_damage(error))
    }
}

/// The clips in the clips folder, kept in a small index so the list is there at once.
pub struct Library {
    root: PathBuf,
    index: Index,
    /// None for an index in memory.
    file: Option<PathBuf>,
    repair: Option<Repair>,
}

impl Library {
    pub fn open(index_file: &Path, root: &Path) -> Result<Self, LibraryError> {
        if let Some(folder) = index_file.parent() {
            fs::create_dir_all(folder)?;
        }
        let (index, repair) = backup::open(index_file)?;
        let mut library = Self::with_index(index, root)?;
        library.file = Some(index_file.to_owned());
        library.repair = repair;
        library.back_up();
        Ok(library)
    }

    pub fn in_memory(root: &Path) -> Result<Self, LibraryError> {
        Self::with_index(Index::in_memory()?, root)
    }

    fn with_index(mut index: Index, root: &Path) -> Result<Self, LibraryError> {
        let key = root.to_string_lossy();
        if index.root()?.as_deref() != Some(key.as_ref()) {
            index.set_root(&key, false)?;
        }
        Ok(Self {
            root: root.to_owned(),
            index,
            file: None,
            repair: None,
        })
    }

    /// Set when opening the index had to replace its file.
    pub fn repair(&self) -> Option<Repair> {
        self.repair
    }

    /// Favorites are the one thing in the index that the clips themselves cannot give back.
    fn back_up(&self) {
        if let Some(file) = &self.file {
            backup::save(&self.index, file);
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Uses another clips folder. With `moving`, the clips of the old one are expected to
    /// follow: their favorites are kept and [`Library::moving_from`] tells where they are.
    pub fn change_root(&mut self, root: &Path, moving: bool) -> Result<(), LibraryError> {
        self.index.set_root(&root.to_string_lossy(), moving)?;
        self.root = root.to_owned();
        self.back_up();
        Ok(())
    }

    /// The old clips folder while its clips are on their way to the current one.
    pub fn moving_from(&self) -> Result<Option<PathBuf>, LibraryError> {
        Ok(self.index.moving_from()?.map(PathBuf::from))
    }

    pub fn finish_moving(&self) -> Result<(), LibraryError> {
        Ok(self.index.set_moving_from(None)?)
    }

    /// Brings the index in line with the clips folder. Only new and changed files are read.
    /// A missing clips folder, such as an unplugged drive, leaves the index as it is.
    pub fn refresh(&mut self) -> Result<Changes, LibraryError> {
        let Scan {
            clips: disk,
            unreadable,
        } = match scan(&self.root) {
            Ok(scan) => scan,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(LibraryError::RootMissing(self.root.clone()));
            }
            Err(error) => return Err(error.into()),
        };
        let stored: HashMap<String, Stored> = self.index.stored()?.into_iter().collect();
        let skipped = |path: &str| {
            unreadable
                .iter()
                .any(|game| path.starts_with(&format!("{game}/")))
        };

        let removed: Vec<&String> = stored
            .keys()
            .filter(|path| !disk.contains_key(*path) && !skipped(path))
            .collect();
        let mut fresh: Vec<(&String, &DiskClip, bool)> = Vec::new();
        let mut updated = 0;
        for (path, clip) in &disk {
            match stored.get(path) {
                None => fresh.push((path, clip, false)),
                Some(old)
                    if old.size != clip.size
                        || old.modified_ms != clip.modified_ms
                        || old.recorded_ms != clip.recorded_ms =>
                {
                    updated += 1;
                    fresh.push((path, clip, old.favorite));
                }
                Some(_) => {}
            }
        }
        let added = fresh.len() - updated;
        let gone = keep_favorites_of_moved_clips(&mut fresh, &removed, &stored);

        let root = self.root.to_string_lossy();
        let kept = self.index.kept_favorites(&root)?;
        for (path, _, favorite) in &mut fresh {
            *favorite |= kept.contains(*path);
        }

        let videos = probe_all(&self.root, &fresh);
        let tx = self.index.transaction()?;
        for path in &removed {
            index::remove(&tx, path)?;
        }
        for path in gone {
            index::keep_favorite(&tx, &root, path)?;
        }
        for ((path, clip, favorite), probed) in fresh.iter().zip(&videos) {
            let video = match probed {
                Probed::Read(video) => video.as_ref(),
                Probed::Busy => None,
            };
            let mut clip = (*clip).clone();
            if matches!(probed, Probed::Busy) {
                clip.modified_ms = RETRY_NEXT_TIME;
            }
            index::upsert(&tx, path, &clip, video, *favorite)?;
            if kept.contains(*path) {
                index::forget_kept_favorite(&tx, &root, path)?;
            }
        }
        tx.commit()?;
        Ok(Changes {
            added,
            removed: removed.len(),
            updated,
        })
    }

    pub fn clips(&self, filter: &Filter) -> Result<Vec<Clip>, LibraryError> {
        let entries = self.index.clips(filter)?;
        Ok(entries.into_iter().map(|entry| self.clip(entry)).collect())
    }

    pub fn get(&self, path: &Path) -> Result<Option<Clip>, LibraryError> {
        let Some(relative) = self.relative(path) else {
            return Ok(None);
        };
        Ok(self.index.clip(&relative)?.map(|entry| self.clip(entry)))
    }

    pub fn games(&self) -> Result<Vec<GameSummary>, LibraryError> {
        Ok(self.index.games()?)
    }

    pub fn totals(&self) -> Result<Totals, LibraryError> {
        Ok(self.index.totals()?)
    }

    pub fn set_favorite(&self, path: &Path, favorite: bool) -> Result<(), LibraryError> {
        let relative = self
            .relative(path)
            .ok_or_else(|| LibraryError::NotInLibrary(path.to_owned()))?;
        if self.index.set_favorite(&relative, favorite)? {
            self.back_up();
            Ok(())
        } else {
            Err(LibraryError::NotInLibrary(path.to_owned()))
        }
    }

    /// Takes out a clip that was thrown away, so a new clip with its name starts afresh.
    pub fn forget(&self, path: &Path) -> Result<(), LibraryError> {
        if let Some(relative) = self.relative(path) {
            self.index.remove_clip(&relative)?;
        }
        Ok(())
    }

    /// Renames the clip's file and returns its new path. Never replaces another clip: a name
    /// that is taken gets a number, like "Name (2)".
    pub fn rename(&self, path: &Path, new_name: &str) -> Result<PathBuf, LibraryError> {
        let not_found = || LibraryError::NotInLibrary(path.to_owned());
        let relative = self.relative(path).ok_or_else(not_found)?;
        let entry = self.index.clip(&relative)?.ok_or_else(not_found)?;
        let wanted = safe_name(new_name);
        for number in 1..=MAX_NAME_NUMBER {
            let name = numbered(&wanted, number);
            if name == entry.name {
                return Ok(path.to_owned());
            }
            let file_name = format!("{name}.{CLIP_EXTENSION}");
            let target_relative = relative_path(entry.game.as_deref(), &file_name);
            let target = full_path(&self.root, &target_relative);
            if name.to_lowercase() == entry.name.to_lowercase() {
                fs::rename(path, &target)?;
            } else {
                match move_file(path, &target) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    result => result?,
                }
            }
            self.index.move_clip(&relative, &target_relative, &name)?;
            if entry.favorite {
                self.back_up();
            }
            return Ok(target);
        }
        Err(LibraryError::NameTaken(wanted))
    }

    fn clip(&self, entry: Entry) -> Clip {
        Clip {
            path: full_path(&self.root, &entry.path),
            game: entry.game,
            name: entry.name,
            size: entry.size,
            recorded_ms: entry.recorded_ms,
            modified_ms: entry.modified_ms,
            video: entry.video,
            favorite: entry.favorite,
        }
    }

    fn relative(&self, path: &Path) -> Option<String> {
        let inside = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<&str> = inside
            .components()
            .map(|part| match part {
                Component::Normal(part) => part.to_str(),
                _ => None,
            })
            .collect::<Option<_>>()?;
        match parts.as_slice() {
            [file] => clip_name(file).map(|_| relative_path(None, file)),
            [game, file] => clip_name(file).map(|_| relative_path(Some(game), file)),
            _ => None,
        }
    }
}

/// A clip renamed or moved to another game folder outside Rewind shows up as one clip gone
/// and one new clip with the same size and time; it keeps being a favorite. Gives the
/// favorites that are gone without such a new clip.
fn keep_favorites_of_moved_clips<'a>(
    fresh: &mut [(&String, &DiskClip, bool)],
    removed: &[&'a String],
    stored: &HashMap<String, Stored>,
) -> Vec<&'a String> {
    let mut gone = Vec::new();
    for path in removed {
        let Some(old) = stored.get(*path).filter(|old| old.favorite) else {
            continue;
        };
        let mut matches = fresh
            .iter_mut()
            .filter(|(_, clip, _)| clip.size == old.size && clip.modified_ms == old.modified_ms);
        if let (Some(moved), None) = (matches.next(), matches.next()) {
            moved.2 = true;
        } else {
            gone.push(*path);
        }
    }
    gone
}

#[derive(Clone)]
enum Probed {
    Read(Option<VideoInfo>),
    /// The file could not be opened right now, for example while it is being copied.
    Busy,
}

fn probe_all(root: &Path, fresh: &[(&String, &DiskClip, bool)]) -> Vec<Probed> {
    let paths: Vec<PathBuf> = fresh
        .iter()
        .map(|(path, ..)| full_path(root, path))
        .collect();
    let threads = thread::available_parallelism()
        .map_or(1, |count| count.get())
        .clamp(1, MAX_PROBE_THREADS)
        .min(paths.len().max(1));
    if threads <= 1 {
        return paths.iter().map(|path| probe_logged(path)).collect();
    }
    let results = Mutex::new(vec![Probed::Busy; paths.len()]);
    let next = std::sync::atomic::AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(path) = paths.get(i) else { break };
                    let video = probe_logged(path);
                    if let Ok(mut results) = results.lock() {
                        results[i] = video;
                    }
                }
            });
        }
    });
    results.into_inner().unwrap_or_default()
}

fn probe_logged(path: &Path) -> Probed {
    match probe(path) {
        Ok(video) => Probed::Read(Some(video)),
        Err(error) => {
            tracing::debug!("cannot read {}: {error}", path.display());
            match error.kind() {
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => Probed::Read(None),
                _ => Probed::Busy,
            }
        }
    }
}
