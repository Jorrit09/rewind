mod backfill;
mod clips;
mod sidebar;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use rewind_core::naming::LocalTime;
use rewind_core::paths;
use rewind_core::status::RECORDER_INSTANCE;
use rewind_core::thumbnail;
use rewind_library::{Filter, Library, LibraryError};
use rewind_platform_windows::{FileWatch, disk_space, instance_running, local_time, local_time_at};
use slint::{ComponentHandle, Weak};

use crate::grid::Card;
use crate::ui::App;
use backfill::Missing;
use sidebar::{SidebarClips, Status};

const CHECK_EVERY: Duration = Duration::from_secs(5);
const FEED_THREAD: &str = "library";
/// Pictures of clips that are gone stay this long, as a clip being saved may not be indexed yet.
const KEEP_UNKNOWN_PICTURES: Duration = Duration::from_secs(3600);

/// Keeps the sidebar and the grid in step with the clips folder, the drive and the recorder.
pub struct Feed {
    _clips_watch: Option<FileWatch>,
    _pictures_watch: Option<FileWatch>,
    _changed: Sender<()>,
}

struct Snapshot {
    sidebar: SidebarClips,
    cards: Vec<Card>,
    today: LocalTime,
}

pub fn start(app: &App, clips: PathBuf) -> Feed {
    sidebar::connect(app);
    clips::connect(app);
    let (changed, changes) = mpsc::channel();
    if let Err(error) = fs::create_dir_all(&clips) {
        tracing::warn!(folder = %clips.display(), "cannot create the clips folder: {error}");
    }
    let watch = FileWatch::folder(&clips, {
        let changed = changed.clone();
        Box::new(move || {
            let _ = changed.send(());
        })
    })
    .inspect_err(|error| tracing::warn!("cannot watch the clips folder: {error}"))
    .ok();
    let pictures_watch = watch_pictures(app);
    let missing = backfill::start();
    let app = app.as_weak();
    let spawned = thread::Builder::new()
        .name(FEED_THREAD.to_owned())
        .spawn(move || feed(&app, &clips, &changes, missing.as_ref()));
    if let Err(error) = spawned {
        tracing::error!("cannot start the library thread: {error}");
    }
    Feed {
        _clips_watch: watch,
        _pictures_watch: pictures_watch,
        _changed: changed,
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
    root: &Path,
    changes: &Receiver<()>,
    missing: Option<&Sender<Vec<Missing>>>,
) {
    let mut library = None;
    let mut clips_changed = true;
    let mut shown = None;
    let mut today = None;
    loop {
        if library.is_none() {
            library = Library::open(&paths::library_file(), root)
                .inspect_err(|error| tracing::warn!("cannot open the library: {error}"))
                .ok();
            clips_changed |= library.is_some();
        }
        let now = local_time();
        clips_changed |= today.replace(now.day_number()) != Some(now.day_number());
        let snapshot = match (&mut library, clips_changed) {
            (Some(library), true) => read(library, now, missing)
                .inspect_err(|error| tracing::warn!("cannot read the library: {error}"))
                .ok(),
            _ => None,
        };
        let status = Status {
            recorder_running: instance_running(RECORDER_INSTANCE),
            space: disk_space(root).ok().map(|space| (space.free, space.total)),
        };
        if snapshot.is_some() || shown != Some(status) {
            shown = Some(status);
            show(app, snapshot, status);
        }
        match changes.recv_timeout(CHECK_EVERY) {
            Ok(()) => {
                while changes.try_recv().is_ok() {}
                clips_changed = true;
            }
            Err(RecvTimeoutError::Timeout) => clips_changed = false,
            Err(RecvTimeoutError::Disconnected) => return,
        }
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
