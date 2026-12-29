mod backfill;
mod capture;
pub mod clips;
mod folder;
mod rescued;
mod sidebar;
mod toast;
mod trash;
mod trim;
mod update;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use rewind_core::naming::LocalTime;
use rewind_core::paths;
use rewind_core::thumbnail;
use rewind_library::{Clip, Filter, Library, LibraryError};
use rewind_platform_windows::{
    AppListener, AppMessage, FileWatch, disk_space, install_recorder_update, is_in_use, local_time,
    local_time_at, recorder_update, show_in_folder,
};
use slint::{ComponentHandle, Weak};

use crate::frame;
use crate::graphics;
use crate::grid::Card;
use crate::settings::SettingsLink;
use crate::ui::{App, ClipsProblem, RecorderState, ToastKind};
use backfill::Missing;
use folder::{ClipsFolder, FolderRequest};
use sidebar::{SidebarClips, Status};
use trash::Trash;
use trim::{Trimmed, Trims};
use update::UpdateProgress;

const CHECK_EVERY: Duration = Duration::from_secs(5);
const FEED_THREAD: &str = "library";
/// Pictures of clips that are gone stay this long, as a clip being saved may not be indexed yet.
const KEEP_UNKNOWN_PICTURES: Duration = Duration::from_secs(3600);

const WAIT_FOR_FILE: Duration = Duration::from_secs(1);
/// How long closing the app waits for a part of a clip that is being saved.
const FINISH_TRIM: Duration = Duration::from_secs(60);
const FINISH_REQUESTS: Duration = Duration::from_secs(5);

/// Keeps the sidebar and the grid in step with the clips folder, the drive and the recorder.
pub struct Feed {
    pictures_watch: Option<FileWatch>,
    messages: Option<AppListener>,
    requests: Sender<Request>,
    trims: Trims,
}

impl Feed {
    /// Ends what the user asked for just before closing the app.
    pub fn finish(self) {
        // A second start of the app no longer finds this one and waits for it to be gone.
        drop((self.messages, self.pictures_watch));
        self.trims.wait(FINISH_TRIM);
        let (done, finished) = mpsc::channel();
        if self.requests.send(Request::Finish(done)).is_ok()
            && finished.recv_timeout(FINISH_REQUESTS).is_err()
        {
            tracing::warn!("closing before the last change was done");
        }
    }
}

/// What the library thread is asked to do.
pub enum Request {
    Refresh,
    CheckRecorder,
    InstallUpdate,
    Favorite(PathBuf, bool),
    Rename(PathBuf, String),
    ShowInFolder(PathBuf),
    Trash(PathBuf),
    Restore(PathBuf),
    Trimmed(Trimmed),
    Folder(FolderRequest),
    Finish(Sender<()>),
}

struct Snapshot {
    sidebar: SidebarClips,
    cards: Vec<Card>,
    today: LocalTime,
}

pub fn start(app: &App, clips: PathBuf, settings: SettingsLink) -> Feed {
    let (requests, received) = mpsc::channel();
    sidebar::connect(app, requests.clone());
    clips::connect(app, requests.clone());
    let trims = Trims::default();
    trim::connect(app, requests.clone(), trims.clone());
    folder::connect(app, &requests);
    let pictures_watch = watch_pictures(app);
    let messages = AppListener::start({
        let requests = requests.clone();
        let app = app.as_weak();
        Box::new(move |message| match message {
            AppMessage::RecorderChanged => {
                let _ = requests.send(Request::CheckRecorder);
                settings.recorder_changed();
            }
            AppMessage::Show => frame::bring_to_front(&app),
            AppMessage::ShowSettings => {
                frame::bring_to_front(&app);
                let _ = app.upgrade_in_event_loop(|app| {
                    if !app.get_onboarding_shown() {
                        app.set_settings_shown(true);
                    }
                });
            }
            AppMessage::Quit => {
                let _ = slint::quit_event_loop();
            }
        })
    })
    .inspect_err(|error| tracing::warn!("cannot hear from the recorder: {error}"))
    .ok();
    let missing = backfill::start();
    let app = app.as_weak();
    let own_requests = requests.clone();
    let spawned = thread::Builder::new()
        .name(FEED_THREAD.to_owned())
        .spawn(move || {
            let folder = ClipsFolder::new(app.clone(), clips, own_requests);
            feed(&app, folder, &received, missing.as_ref());
        });
    if let Err(error) = spawned {
        tracing::error!("cannot start the library thread: {error}");
    }
    Feed {
        pictures_watch,
        messages,
        requests,
        trims,
    }
}

fn watch_pictures(app: &App) -> Option<FileWatch> {
    let folder = paths::thumbnails_dir();
    if let Err(error) = fs::create_dir_all(&folder) {
        tracing::warn!(folder = %folder.display(), "cannot create the pictures folder: {error}");
    }
    let app = app.as_weak();
    FileWatch::folder(
        &folder,
        Box::new(move || {
            let _ = app.upgrade_in_event_loop(|app| clips::pictures_changed(&app));
        }),
    )
    .inspect_err(|error| tracing::warn!("cannot watch the pictures folder: {error}"))
    .ok()
}

fn feed(
    app: &Weak<App>,
    mut folder: ClipsFolder,
    requests: &Receiver<Request>,
    missing: Option<&Sender<Vec<Missing>>>,
) {
    let mut library = None;
    let mut unavailable = false;
    let mut trash = Trash::default();
    let mut progress = UpdateProgress::default();
    let mut clips_changed = true;
    let mut shown = None;
    let mut today = None;
    let mut empty = false;
    let mut listed = false;
    let mut capture = capture::read();
    // Only tried while nothing is recorded, and once.
    let mut card = None;
    loop {
        if library.is_none() {
            library = Library::open(&paths::library_file(), folder.root())
                .inspect_err(|error| tracing::warn!("cannot open the library: {error}"))
                .ok();
            unavailable = library.is_none();
            clips_changed |= library.is_some();
            if let Some(library) = &library {
                folder.resume_move(library);
                if let Some(repair) = library.repair() {
                    toast::repaired(app, repair);
                }
            }
        }
        clips_changed |= folder.look(library.as_ref());
        let now = local_time();
        clips_changed |= today.replace(now.day_number()) != Some(now.day_number());
        let read = clips_changed && !folder.missing();
        if let (Some(open), true) = (&library, read && !listed) {
            show_stored(app, open, now);
            listed = true;
        }
        let snapshot = match (&mut library, read) {
            (Some(open), true) => match look_and_list(open, now, missing) {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    tracing::warn!("cannot read the library: {error}");
                    if error.is_damage() {
                        library = None;
                    }
                    None
                }
            },
            _ => None,
        };
        if let Some(snapshot) = &snapshot {
            empty = snapshot.cards.is_empty();
        }
        if empty {
            capture = capture::read();
        }
        // Asked before the status, so a recorder that quits in between counts as gone.
        let ready = recorder_update();
        let recorder = sidebar::recorder_state();
        let answers = !matches!(recorder, RecorderState::Unknown | RecorderState::Stopped);
        match recorder {
            RecorderState::Recording => card = None,
            RecorderState::Failed | RecorderState::Stopped => {
                card.get_or_insert_with(graphics::unsupported);
            }
            _ => {}
        }
        let status = Status {
            recorder,
            unsupported: card.clone().flatten(),
            update: progress.follow(answers, ready, Instant::now()),
            capture: capture.clone(),
            problem: if unavailable {
                ClipsProblem::ListUnavailable
            } else if folder.missing() {
                ClipsProblem::FolderMissing
            } else {
                ClipsProblem::None
            },
            space: disk_space(folder.root())
                .ok()
                .map(|space| (space.free, space.total)),
        };
        if snapshot.is_some() || shown.as_ref() != Some(&status) {
            shown = Some(status.clone());
            show(app, snapshot, status);
        }
        clips_changed = false;
        let first = match requests.recv_timeout(CHECK_EVERY) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        for request in std::iter::once(first).chain(requests.try_iter()) {
            clips_changed |= match request {
                Request::Folder(request) => folder.handle(request, &mut library),
                Request::CheckRecorder => folder.follow_settings(&mut library),
                request => handle(app, &mut library, &mut trash, &mut progress, request),
            };
        }
    }
}

/// Does what was asked and says whether the clips may have changed.
fn handle(
    app: &Weak<App>,
    library: &mut Option<Library>,
    trash: &mut Trash,
    progress: &mut UpdateProgress,
    request: Request,
) -> bool {
    match request {
        Request::Refresh => {}
        Request::CheckRecorder | Request::Folder(_) => return false,
        Request::Finish(done) => {
            let _ = done.send(());
            return false;
        }
        Request::InstallUpdate => {
            install_update(progress);
            return false;
        }
        Request::Favorite(clip, favorite) => {
            if let Err(error) = change(library.as_ref(), |l| l.set_favorite(&clip, favorite)) {
                tracing::warn!(clip = %clip.display(), "cannot change the favorite: {error}");
                toast::failed(app, ToastKind::ChangeFailed, &clip);
            }
        }
        Request::Rename(clip, name) => {
            if let Err(error) = change(library.as_ref(), |l| rename(l, &clip, &name)) {
                tracing::warn!(clip = %clip.display(), "cannot rename the clip: {error}");
                toast::failed(app, ToastKind::RenameFailed, &clip);
            }
        }
        Request::ShowInFolder(clip) => {
            if let Err(error) = show_in_folder(&clip) {
                tracing::warn!(clip = %clip.display(), "cannot show the clip in its folder: {error}");
                toast::failed(app, ToastKind::NotShown, &clip);
            }
            return false;
        }
        Request::Trash(clip) => {
            if let Err(error) = trash.add(library.as_ref(), &clip) {
                tracing::warn!(clip = %clip.display(), "cannot move the clip to the trash: {error}");
                toast::failed(app, ToastKind::TrashFailed, &clip);
            }
        }
        Request::Restore(clip) => match trash.restore(library.as_mut(), &clip) {
            Ok(()) => trim::file_changed(app, &clip),
            Err(error) => {
                tracing::warn!(clip = %clip.display(), "cannot restore the clip: {error}");
                toast::failed(app, ToastKind::RestoreFailed, &clip);
            }
        },
        Request::Trimmed(trimmed) => trim::place(app, library.as_ref(), trash, trimmed),
    }
    true
}

fn install_update(progress: &mut UpdateProgress) {
    if progress.installing() {
        return;
    }
    let Some(version) = recorder_update() else {
        return;
    };
    if install_recorder_update() {
        progress.begin(version, Instant::now());
    } else {
        tracing::warn!(version, "the recorder cannot install the update");
    }
}

fn change(
    library: Option<&Library>,
    act: impl FnOnce(&Library) -> Result<(), LibraryError>,
) -> Result<(), String> {
    match library {
        Some(library) => act(library).map_err(|error| error.to_string()),
        None => Err("the library is not open".to_owned()),
    }
}

/// Tries again for a moment, as a virus scanner or the pictures of the clip may hold the file.
fn rename(library: &Library, clip: &Path, name: &str) -> Result<(), LibraryError> {
    let started = Instant::now();
    loop {
        match library.rename(clip, name) {
            Err(LibraryError::Io(error))
                if is_in_use(&error) && started.elapsed() < WAIT_FOR_FILE =>
            {
                thread::sleep(WAIT_FOR_FILE / 10);
            }
            result => return result.map(|_| ()),
        }
    }
}

/// Shows the clips as they were last time, as looking through the folder can take a while.
fn show_stored(app: &Weak<App>, library: &Library, today: LocalTime) {
    let stored = library
        .clips(&Filter::All)
        .and_then(|clips| list(library, &clips, today));
    match stored {
        Ok(stored) if !stored.cards.is_empty() => {
            let _ = app.upgrade_in_event_loop(move |app| show_clips(&app, stored));
        }
        Ok(_) => {}
        Err(error) => tracing::debug!("cannot show the stored list: {error}"),
    }
}

fn look_and_list(
    library: &mut Library,
    today: LocalTime,
    missing: Option<&Sender<Vec<Missing>>>,
) -> Result<Snapshot, LibraryError> {
    library.refresh()?;
    let clips = library.clips(&Filter::All)?;
    let thumbnails = paths::thumbnails_dir();
    if let Err(error) = thumbnail::prune(
        &thumbnails,
        clips.iter().map(|clip| (clip.size, clip.modified_ms)),
        KEEP_UNKNOWN_PICTURES,
    ) {
        tracing::debug!("cannot clear old pictures: {error}");
    }
    if let Some(missing) = missing {
        let _ = missing.send(
            clips
                .iter()
                .map(|clip| Missing {
                    clip: clip.path.clone(),
                    modified: UNIX_EPOCH
                        + Duration::from_millis(u64::try_from(clip.modified_ms).unwrap_or(0)),
                    pictures: clip.thumbnails(&thumbnails),
                })
                .collect(),
        );
    }
    list(library, &clips, today)
}

fn list(library: &Library, clips: &[Clip], today: LocalTime) -> Result<Snapshot, LibraryError> {
    let thumbnails = paths::thumbnails_dir();
    let cards = clips
        .iter()
        .map(|clip| Card::new(clip, &thumbnails, recorded_at(clip.recorded_ms)))
        .collect();
    Ok(Snapshot {
        sidebar: sidebar::read(library)?,
        cards,
        today,
    })
}

fn recorded_at(unix_ms: i64) -> Option<LocalTime> {
    (unix_ms > 0).then(|| local_time_at(unix_ms)).flatten()
}

fn show(app: &Weak<App>, snapshot: Option<Snapshot>, status: Status) {
    let _ = app.upgrade_in_event_loop(move |app| {
        if let Some(snapshot) = snapshot {
            show_clips(&app, snapshot);
        }
        sidebar::show_status(&app, status);
    });
}

fn show_clips(app: &App, snapshot: Snapshot) {
    sidebar::show_clips(app, snapshot.sidebar);
    clips::show(app, snapshot.cards, snapshot.today);
}
