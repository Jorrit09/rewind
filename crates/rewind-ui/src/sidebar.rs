use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rewind_core::naming::NO_GAME_FOLDER;
use rewind_core::paths;
use rewind_core::status::RECORDER_INSTANCE;
use rewind_library::{GameSummary, Library, LibraryError, Totals};
use rewind_platform_windows::{FileWatch, disk_space, instance_running, open_settings};
use slint::{ComponentHandle, Image, ModelRc, VecModel, Weak};

use crate::format::size_text;
use crate::ui::{App, GameEntry, Section};

const CHECK_EVERY: Duration = Duration::from_secs(5);
const FEED_THREAD: &str = "library";

/// Keeps the sidebar in step with the clips folder, the drive and the recorder.
pub struct Sidebar {
    _watch: Option<FileWatch>,
    _changed: Sender<()>,
}

struct Clips {
    totals: Totals,
    games: Vec<GameSummary>,
}

#[derive(Clone, Copy, PartialEq)]
struct Status {
    recorder_running: bool,
    space: Option<(u64, u64)>,
}

pub fn start(app: &App, clips: PathBuf) -> Sidebar {
    app.on_open_settings(|| {
        if let Err(error) = open_settings(&paths::config_file()) {
            tracing::warn!("{error}");
        }
    });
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
    let app = app.as_weak();
    let spawned = thread::Builder::new()
        .name(FEED_THREAD.to_owned())
        .spawn(move || feed(&app, &clips, &changes));
    if let Err(error) = spawned {
        tracing::error!("cannot start the library thread: {error}");
    }
    Sidebar {
        _watch: watch,
        _changed: changed,
    }
}

fn feed(app: &Weak<App>, root: &Path, changes: &Receiver<()>) {
    let mut library = None;
    let mut clips_changed = true;
    let mut shown = None;
    loop {
        if library.is_none() {
            library = Library::open(&paths::library_file(), root)
                .inspect_err(|error| tracing::warn!("cannot open the library: {error}"))
                .ok();
            clips_changed |= library.is_some();
        }
        let clips = match (&mut library, clips_changed) {
            (Some(library), true) => read(library)
                .inspect_err(|error| tracing::warn!("cannot read the library: {error}"))
                .ok(),
            _ => None,
        };
        let status = Status {
            recorder_running: instance_running(RECORDER_INSTANCE),
            space: disk_space(root).ok().map(|space| (space.free, space.total)),
        };
        if clips.is_some() || shown != Some(status) {
            shown = Some(status);
            show(app, clips, status);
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

fn read(library: &mut Library) -> Result<Clips, LibraryError> {
    library.refresh()?;
    let mut games = library.games()?;
    games.sort_by(|a, b| {
        (a.name == NO_GAME_FOLDER)
            .cmp(&(b.name == NO_GAME_FOLDER))
            .then(b.clips.cmp(&a.clips))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Clips {
        totals: library.totals()?,
        games,
    })
}

fn show(app: &Weak<App>, clips: Option<Clips>, status: Status) {
    let _ = app.upgrade_in_event_loop(move |app| {
        if let Some(clips) = clips {
            show_clips(&app, clips);
        }
        app.set_recorder_running(status.recorder_running);
        match status.space {
            Some((free, total)) if total > 0 => {
                app.set_storage_free(size_text(free).into());
                app.set_storage_used((1.0 - free as f64 / total as f64) as f32);
            }
            _ => app.set_storage_free("".into()),
        }
    });
}

fn show_clips(app: &App, clips: Clips) {
    app.set_all_clips(clips.totals.clips.to_string().into());
    app.set_favorites(clips.totals.favorites.to_string().into());
    let entries: Vec<GameEntry> = clips.games.iter().map(entry).collect();
    if app.get_section() == Section::Game
        && !entries
            .iter()
            .any(|game| game.folder == app.get_section_game())
    {
        app.set_section(Section::All);
    }
    app.set_games(ModelRc::new(VecModel::from(entries)));
}

fn entry(game: &GameSummary) -> GameEntry {
    let desktop = game.name == NO_GAME_FOLDER;
    let icon = if desktop {
        Image::default()
    } else {
        Image::load_from_path(&paths::game_icon_file(&game.name)).unwrap_or_default()
    };
    GameEntry {
        folder: game.name.as_str().into(),
        name: game.name.as_str().into(),
        letter: letter(&game.name).into(),
        clips: game.clips.to_string().into(),
        icon,
        desktop,
    }
}

fn letter(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}
