mod backfill;
mod capture;
pub mod clips;
mod folder;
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
use rewind_library::{Filter, Library, LibraryError};
use rewind_platform_windows::{
    AppListener, AppMessage, FileWatch, disk_space, install_recorder_update, local_time,
    local_time_at, recorder_update, show_in_folder,
};
use slint::{ComponentHandle, Weak};

use crate::frame;
use crate::graphics;
use crate::grid::Card;
use crate::settings::SettingsLink;
use crate::ui::{App, RecorderState, ToastKind};
use backfill::Missing;
use folder::{ClipsFolder, FolderRequest};
use sidebar::{SidebarClips, Status};
use trash::Trash;
use trim::Trimmed;
use update::UpdateProgress;

const CHECK_EVERY: Duration = Duration::from_secs(5);
const FEED_THREAD: &str = "library";
/// Pictures of clips that are gone stay this long, as a clip being saved may not be indexed yet.
const KEEP_UNKNOWN_PICTURES: Duration = Duration::from_secs(3600);

/// Keeps the sidebar and the grid in step with the clips folder, the drive and the recorder.
pub struct Feed {
    _pictures_watch: Option<FileWatch>,
    _messages: Option<AppListener>,
    _requests: Sender<Request>,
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
    trim::connect(app, requests.clone());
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
        _pictures_watch: pictures_watch,
        _messages: messages,
        _requests: requests,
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
    let mut trash = Trash::default();
    let mut progress = UpdateProgress::default();
    let mut clips_changed = true;
    let mut shown = None;
    let mut today = None;
    let mut empty = false;
    let mut capture = capture::read();
    // Only tried while nothing is recorded, and once.
    let mut card = None;
    loop {
        if library.is_none() {
            library = Library::open(&paths::library_file(), folder.root())
                .inspect_err(|error| tracing::warn!("cannot open the library: {error}"))
                .ok();
            clips_changed |= library.is_some();
            if let Some(library) = &library {
                folder.resume_move(library);
            }
        }
        let now = local_time();
        clips_changed |= today.replace(now.day_number()) != Some(now.day_number());
        let snapshot = match (&mut library, clips_changed) {
            (Some(library), true) => read(library, now, missing)
                .inspect_err(|error| tracing::warn!("cannot read the library: {error}"))
                .ok(),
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
        Request::InstallUpdate => {
            install_update(progress);
            return false;
        }
        Request::Favorite(clip, favorite) => {
            change(library.as_ref(), &clip, "change the favorite", |library| {
                library.set_favorite(&clip, favorite)
            });
        }
        Request::Rename(clip, name) => {
            change(library.as_ref(), &clip, "rename the clip", |library| {
                library.rename(&clip, &name).map(|_| ())
            });
        }
        Request::ShowInFolder(clip) => {
            if let Err(error) = show_in_folder(&clip) {
                tracing::warn!(clip = %clip.display(), "cannot show the clip in its folder: {error}");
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
    clip: &Path,
    what: &str,
    act: impl FnOnce(&Library) -> Result<(), LibraryError>,
) {
    let done = match library {
        Some(library) => act(library).map_err(|error| error.to_string()),
        None => Err("the library is not open".to_owned()),
    };
    if let Err(error) = done {
        tracing::warn!(clip = %clip.display(), "cannot {what}: {error}");
    }
}

fn read(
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
            sidebar::show_clips(&app, snapshot.sidebar);
            clips::show(&app, snapshot.cards, snapshot.today);
        }
        sidebar::show_status(&app, status);
    });
}
