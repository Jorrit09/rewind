use rewind_core::naming::NO_GAME_FOLDER;
use rewind_core::paths;
use rewind_library::{GameSummary, Library, LibraryError, Totals};
use rewind_platform_windows::open_settings;
use slint::{Image, ModelRc, VecModel};

use crate::format::size_text;
use crate::storage::storage_level;
use crate::ui::{App, GameEntry, Section};

pub struct SidebarClips {
    totals: Totals,
    games: Vec<GameSummary>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Status {
    pub recorder_running: bool,
    pub space: Option<(u64, u64)>,
}

pub fn connect(app: &App) {
    app.on_open_settings(|| {
        if let Err(error) = open_settings(&paths::config_file()) {
            tracing::warn!("{error}");
        }
    });
}

pub fn read(library: &Library) -> Result<SidebarClips, LibraryError> {
    let mut games = library.games()?;
    games.sort_by(|a, b| {
        (a.name == NO_GAME_FOLDER)
            .cmp(&(b.name == NO_GAME_FOLDER))
            .then(b.clips.cmp(&a.clips))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(SidebarClips {
        totals: library.totals()?,
        games,
    })
}

pub fn show_status(app: &App, status: Status) {
    app.set_recorder_running(status.recorder_running);
    match status.space {
        Some((free, total)) if total > 0 => {
            app.set_storage_free(size_text(free).into());
            app.set_storage_used((1.0 - free as f64 / total as f64) as f32);
            app.set_storage_level(storage_level(free));
        }
        _ => app.set_storage_free("".into()),
    }
}

pub fn show_clips(app: &App, clips: SidebarClips) {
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
