use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use rewind_core::games::PathKey;
use rewind_core::{config, paths};
use rewind_library::{Library, MoveProgress, Moved, clips_to_move, move_clips};
use rewind_platform_windows::{FileWatch, disk_space, open_folder, pick_folder, same_drive};
use slint::{ComponentHandle, Weak};

use super::Request;
use super::backfill::wait_while_gaming;
use super::rescued;
use crate::format::short_folder;
use crate::ui::{App, FolderProblem, FolderState, Preferences};

const TITLE_ROOM: usize = 26;
const CAPTION_ROOM: usize = 36;
/// A move this short shows no progress.
const SHOW_PROGRESS_AFTER: Duration = Duration::from_millis(400);
/// A clip can be in use for a moment, such as while it is shrunk or played.
const TRIES: usize = 3;
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(15);
const CHECK_STOPPED_EVERY: Duration = Duration::from_millis(200);

/// What the settings ask of the clips folder.
pub enum FolderRequest {
    Open,
    Pick,
    Picked(io::Result<Option<PathBuf>>),
    MoveClips,
    LeaveClips,
    Keep,
    StopMoving,
    Moved(FinishedMove),
}

pub struct FinishedMove {
    from: PathBuf,
    result: io::Result<Moved>,
    /// Tells this move from another one that started since.
    stop: Arc<AtomicBool>,
}

/// The folder with all clips: where it is, choosing another one and moving the clips there.
pub struct ClipsFolder {
    app: Weak<App>,
    requests: Sender<Request>,
    root: PathBuf,
    watch: Option<FileWatch>,
    /// None until the first look.
    there: Option<bool>,
    picking: bool,
    picked: Option<PathBuf>,
    moving: Option<Arc<AtomicBool>>,
}

pub fn connect(app: &App, requests: &Sender<Request>) {
    let send = |request: fn() -> FolderRequest| {
        let requests = requests.clone();
        move || {
            let _ = requests.send(Request::Folder(request()));
        }
    };
    let settings = app.global::<Preferences>();
    settings.on_open_folder(send(|| FolderRequest::Open));
    settings.on_pick_folder(send(|| FolderRequest::Pick));
    settings.on_move_clips(send(|| FolderRequest::MoveClips));
    settings.on_leave_clips(send(|| FolderRequest::LeaveClips));
    settings.on_keep_folder(send(|| FolderRequest::Keep));
    settings.on_stop_moving(send(|| FolderRequest::StopMoving));
}

impl ClipsFolder {
    pub fn new(app: Weak<App>, root: PathBuf, requests: Sender<Request>) -> Self {
        let mut folder = Self {
            app,
            requests,
            root: PathBuf::new(),
            watch: None,
            there: None,
            picking: false,
            picked: None,
            moving: None,
        };
        folder.set_root(root);
        folder
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Goes on with a move that was not finished when the app closed.
    pub fn resume_move(&mut self, library: &Library) {
        match library.moving_from() {
            Ok(Some(from)) if self.moving.is_none() => self.start_moving(from),
            Ok(_) => {}
            Err(error) => tracing::warn!("cannot tell whether clips still have to move: {error}"),
        }
    }

    /// Uses the folder in the settings file, which can be changed outside the app too.
    pub fn follow_settings(&mut self, library: &mut Option<Library>) -> bool {
        match config::load(&paths::config_file()) {
            Ok(config) if config.output_dir != self.root => {
                self.stop_moving();
                self.moving = None;
                self.picked = None;
                self.use_folder(config.output_dir, library, false);
                self.show(FolderState::Shown, FolderProblem::None);
                true
            }
            _ => false,
        }
    }

    /// Does what was asked and says whether the clips may have changed.
    pub fn handle(&mut self, request: FolderRequest, library: &mut Option<Library>) -> bool {
        match request {
            FolderRequest::Open => {
                if let Err(error) = open_folder(&self.root) {
                    tracing::warn!("{error}");
                }
            }
            FolderRequest::Pick => self.pick(),
            FolderRequest::Picked(picked) => {
                self.picking = false;
                match picked {
                    Ok(Some(folder)) => return self.picked(folder, library),
                    Ok(None) => {}
                    Err(error) => tracing::warn!("cannot let a folder be chosen: {error}"),
                }
            }
            FolderRequest::MoveClips => return self.change(library, true),
            FolderRequest::LeaveClips => return self.change(library, false),
            FolderRequest::Keep => {
                self.picked = None;
                self.show(FolderState::Shown, FolderProblem::None);
            }
            FolderRequest::StopMoving => self.stop_moving(),
            FolderRequest::Moved(finished) => {
                self.moved(finished, library.as_ref());
                return true;
            }
        }
        false
    }

    fn pick(&mut self) {
        if self.picking || self.moving.is_some() {
            return;
        }
        let requests = self.requests.clone();
        let start = self.root.clone();
        let spawned = thread::Builder::new()
            .name("folder-picker".to_owned())
            .spawn(move || {
                let picked = FolderRequest::Picked(pick_folder(&start));
                let _ = requests.send(Request::Folder(picked));
            });
        match spawned {
            Ok(_) => self.picking = true,
            Err(error) => tracing::warn!("cannot let a folder be chosen: {error}"),
        }
    }

    fn picked(&mut self, folder: PathBuf, library: &mut Option<Library>) -> bool {
        if self.moving.is_some() {
            return false;
        }
        if PathKey::new(&folder) == PathKey::new(&self.root) {
            self.show(FolderState::Shown, FolderProblem::None);
            return false;
        }
        let shown = short_folder(&folder, TITLE_ROOM);
        if let Err(error) = check_writable(&folder) {
            tracing::warn!(folder = %folder.display(), "cannot save clips there: {error}");
            self.with_settings(move |settings| settings.set_new_folder(shown.into()));
            self.show(FolderState::Shown, FolderProblem::CannotSave);
            return false;
        }
        let (clips, bytes) = clips_to_move(&self.root, &folder).unwrap_or_default();
        self.picked = Some(folder);
        if clips == 0 {
            return self.change(library, false);
        }
        let room = self.has_room(bytes);
        self.with_settings(move |settings| {
            settings.set_new_folder(shown.into());
            settings.set_clips_to_move(count(clips));
            settings.set_room_to_move(room);
        });
        self.show(FolderState::Asking, FolderProblem::None);
        false
    }

    fn has_room(&self, bytes: u64) -> bool {
        self.picked.as_ref().is_some_and(|folder| {
            same_drive(&self.root, folder).unwrap_or(false)
                || disk_space(folder).is_ok_and(|space| space.free > bytes)
        })
    }

    fn change(&mut self, library: &mut Option<Library>, moving: bool) -> bool {
        let Some(folder) = self.picked.take() else {
            return false;
        };
        let changed = config::change(&paths::config_file(), |config| {
            config.output_dir.clone_from(&folder);
        });
        if let Err(error) = changed {
            tracing::warn!("cannot change the clips folder: {error}");
            self.show(FolderState::Shown, FolderProblem::CannotChange);
            return false;
        }
        let from = self.root.clone();
        self.use_folder(folder, library, moving);
        self.show(FolderState::Shown, FolderProblem::None);
        if moving {
            self.start_moving(from);
        }
        true
    }

    fn use_folder(&mut self, folder: PathBuf, library: &mut Option<Library>, moving: bool) {
        tracing::info!(folder = %folder.display(), moving, "using another clips folder");
        self.set_root(folder);
        if let Some(open) = library
            && let Err(error) = open.change_root(&self.root, moving)
        {
            tracing::warn!("cannot point the library at the clips folder: {error}");
            *library = None;
        }
    }

    fn set_root(&mut self, root: PathBuf) {
        self.root = root;
        self.watch = None;
        self.there = None;
        let shown = short_folder(&self.root, TITLE_ROOM);
        self.with_settings(move |settings| settings.set_folder(shown.into()));
    }

    pub fn missing(&self) -> bool {
        self.there == Some(false)
    }

    /// Looks whether the folder is there and says whether that is new. A folder that
    /// had clips is not made again, as it may be on a drive that is not connected.
    pub fn look(&mut self, library: Option<&Library>) -> bool {
        let there = self.root.is_dir() || (library.is_some_and(is_empty) && self.create());
        if self.there.replace(there) == Some(there) {
            return false;
        }
        if there {
            self.watch = self.start_watching();
            rescued::bring_home(&self.app, &self.root);
        } else {
            tracing::warn!(folder = %self.root.display(), "the clips folder is not there");
            self.watch = None;
        }
        there
    }

    fn create(&self) -> bool {
        fs::create_dir_all(&self.root)
            .inspect_err(|error| {
                tracing::debug!(folder = %self.root.display(), "cannot create the clips folder: {error}");
            })
            .is_ok()
    }

    fn start_watching(&self) -> Option<FileWatch> {
        let requests = self.requests.clone();
        let changed = Box::new(move || {
            let _ = requests.send(Request::Refresh);
        });
        FileWatch::folder(&self.root, changed)
            .inspect_err(|error| tracing::warn!("cannot watch the clips folder: {error}"))
            .ok()
    }

    fn start_moving(&mut self, from: PathBuf) {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let app = self.app.clone();
        let requests = self.requests.clone();
        let to = self.root.clone();
        let spawned = thread::Builder::new()
            .name("clip-mover".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let copies = !same_drive(&from, &to).unwrap_or(false);
                let go_on = || !stopped.load(Ordering::Relaxed);
                let result = move_patiently(&from, &to, go_on, |progress| {
                    if copies || started.elapsed() >= SHOW_PROGRESS_AFTER {
                        show_progress(&app, progress);
                    }
                });
                let finished = FinishedMove {
                    from,
                    result,
                    stop: stopped,
                };
                let _ = requests.send(Request::Folder(FolderRequest::Moved(finished)));
            });
        match spawned {
            Ok(_) => self.moving = Some(stop),
            Err(error) => tracing::warn!("cannot move the clips: {error}"),
        }
    }

    fn stop_moving(&self) {
        if let Some(stop) = &self.moving {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn moved(&mut self, finished: FinishedMove, library: Option<&Library>) {
        let FinishedMove { from, result, stop } = finished;
        if !self
            .moving
            .as_ref()
            .is_some_and(|moving| Arc::ptr_eq(moving, &stop))
        {
            return;
        }
        self.moving = None;
        let left = match result {
            Ok(moved) => {
                tracing::info!(moved = moved.moved, left = moved.left, "clips moved");
                if let Some(error) = &moved.problem {
                    tracing::warn!("some clips could not be moved: {error}");
                }
                moved.left
            }
            // The old folder is not there now, such as an unplugged drive: try the next time.
            Err(error) => {
                tracing::warn!(folder = %from.display(), "cannot move the clips: {error}");
                self.show(FolderState::Shown, FolderProblem::None);
                return;
            }
        };
        let finished = left == 0 || stop.load(Ordering::Relaxed);
        if finished && let Some(Err(error)) = library.map(Library::finish_moving) {
            tracing::warn!("cannot finish moving the clips: {error}");
        }
        if left == 0 {
            self.show(FolderState::Shown, FolderProblem::None);
            return;
        }
        let old = short_folder(&from, CAPTION_ROOM);
        self.with_settings(move |settings| {
            settings.set_clips_left(count(left));
            settings.set_old_folder(old.into());
        });
        self.show(FolderState::Shown, FolderProblem::ClipsLeft);
    }

    fn show(&self, state: FolderState, problem: FolderProblem) {
        self.with_settings(move |settings| {
            settings.set_folder_state(state);
            settings.set_folder_problem(problem);
        });
    }

    fn with_settings(&self, change: impl FnOnce(&Preferences<'_>) + Send + 'static) {
        let _ = self
            .app
            .upgrade_in_event_loop(move |app| change(&app.global::<Preferences>()));
    }
}

fn is_empty(library: &Library) -> bool {
    library.totals().is_ok_and(|totals| totals.clips == 0)
}

/// Moves the clips and tries the ones that stay behind a few times more.
fn move_patiently(
    from: &Path,
    to: &Path,
    go_on: impl Fn() -> bool,
    mut show: impl FnMut(MoveProgress),
) -> io::Result<Moved> {
    let mut moved = 0;
    for tries_left in (0..TRIES).rev() {
        let result = move_clips(from, to, |progress| {
            if go_on() {
                show(progress);
                wait_while_gaming();
            }
            go_on()
        })?;
        moved += result.moved;
        let full =
            (result.problem.as_ref()).is_some_and(|e| e.kind() == io::ErrorKind::StorageFull);
        if result.left == 0 || full || tries_left == 0 || !wait(TRY_AGAIN_AFTER, &go_on) {
            return Ok(Moved { moved, ..result });
        }
    }
    Ok(Moved::default())
}

fn wait(time: Duration, go_on: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while go_on() && started.elapsed() < time {
        thread::sleep(CHECK_STOPPED_EVERY);
    }
    go_on()
}

fn show_progress(app: &Weak<App>, progress: MoveProgress) {
    let part = progress.bytes as f64 / progress.all_bytes.max(1) as f64;
    let _ = app.upgrade_in_event_loop(move |app| {
        let settings = app.global::<Preferences>();
        settings.set_clips_moved(count(progress.clips));
        settings.set_clips_to_move(count(progress.all_clips));
        settings.set_move_progress(part as f32);
        settings.set_folder_state(FolderState::Moving);
    });
}

fn check_writable(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let probe = folder.join(format!(".rewind-{}", std::process::id()));
    File::create_new(&probe)?;
    fs::remove_file(probe)
}

fn count(clips: usize) -> i32 {
    i32::try_from(clips).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_only_used_when_files_can_be_made_in_it() {
        let dir = tempfile::tempdir().unwrap();
        check_writable(&dir.path().join("new")).unwrap();
        assert_eq!(fs::read_dir(dir.path().join("new")).unwrap().count(), 0);
        let file = dir.path().join("file");
        fs::write(&file, b"").unwrap();
        assert!(check_writable(&file).is_err());
    }
}
