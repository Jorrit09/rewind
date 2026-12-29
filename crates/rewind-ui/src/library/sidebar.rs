use std::sync::mpsc::Sender;

use rewind_core::naming::NO_GAME_FOLDER;
use rewind_core::paths;
use rewind_core::status::{RECORDER_INSTANCE, RecorderStatus};
use rewind_library::{GameSummary, Library, LibraryError, Totals};
use rewind_platform_windows::{instance_running, recorder_status, set_recorder_paused};
use slint::{Image, ModelRc, VecModel};

use crate::format::{letter, size_text};
use crate::graphics::{self, Unsupported};
use crate::storage::storage_level;
use crate::ui::{App, ClipsProblem, GameEntry, RecorderState, Section};

use super::Request;
use super::capture::{self, Capture};
use super::update::Update;

pub struct SidebarClips {
    totals: Totals,
    games: Vec<GameSummary>,
}

#[derive(Clone, PartialEq)]
pub struct Status {
    pub recorder: RecorderState,
    pub unsupported: Option<Unsupported>,
    pub space: Option<(u64, u64)>,
    pub update: Option<Update>,
    pub capture: Capture,
    pub problem: ClipsProblem,
}

pub fn connect(app: &App, requests: Sender<Request>) {
    app.on_install_update(move || {
        let _ = requests.send(Request::InstallUpdate);
    });
    app.on_set_paused(|paused| {
        if !set_recorder_paused(paused) {
            tracing::warn!(paused, "cannot reach the recorder");
        }
    });
}

/// What the recorder is doing; unknown while it starts, stops or reads new settings.
pub fn recorder_state() -> RecorderState {
    match recorder_status() {
        Some(RecorderStatus::Recording) => RecorderState::Recording,
        Some(RecorderStatus::Paused) => RecorderState::Paused,
        Some(RecorderStatus::Error) => RecorderState::Failed,
        None if instance_running(RECORDER_INSTANCE) => RecorderState::Unknown,
        None => RecorderState::Stopped,
    }
}

pub fn read(library: &Library) -> Result<SidebarClips, LibraryError> {
    Ok(SidebarClips {
        totals: library.totals()?,
        games: library.games()?,
    })
}

pub fn show_status(app: &App, status: Status) {
    // The recorder may still seem fine while the onboarding tells that it cannot record.
    if status.unsupported.is_some() || !app.get_onboarding_shown() {
        graphics::show(app, status.unsupported.as_ref());
    }
    app.set_recorder(if status.unsupported.is_some() {
        RecorderState::Unsupported
    } else {
        status.recorder
    });
    capture::show(app, &status.capture);
    app.set_clips_problem(status.problem);
    app.set_update_installing(
        status
            .update
            .as_ref()
            .is_some_and(|update| update.installing),
    );
    app.set_update_version(
        status
            .update
            .map(|update| update.version)
            .unwrap_or_default()
            .into(),
    );
    match status.space {
        Some((free, total)) if total > 0 => {
            app.set_storage_free(size_text(free).into());
            app.set_storage_total(total as f32);
            app.set_storage_used((1.0 - free as f64 / total as f64) as f32);
            app.set_storage_level(storage_level(free));
        }
        _ => app.set_storage_free("".into()),
    }
}

pub fn show_clips(app: &App, clips: SidebarClips) {
    app.set_clips_known(true);
    app.set_all_clips(count(clips.totals.clips));
    app.set_all_size(size_text(clips.totals.bytes).into());
    app.set_all_bytes(clips.totals.bytes as f32);
    app.set_favorites(count(clips.totals.favorites));
    let entries: Vec<GameEntry> = clips.games.iter().map(entry).collect();
    if app.get_section() == Section::Game {
        match entries
            .iter()
            .find(|game| game.folder == app.get_section_game())
        {
            Some(game) => app.set_section_entry(game.clone()),
            None => app.set_section(Section::All),
        }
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
        clips: count(game.clips),
        size: size_text(game.bytes).into(),
        icon,
        desktop,
    }
}

fn count(clips: u64) -> i32 {
    i32::try_from(clips).unwrap_or(i32::MAX)
}
