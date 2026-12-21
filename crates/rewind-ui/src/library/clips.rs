use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use rewind_core::naming::LocalTime;
use rewind_core::thumbnail::STRIP_FRAMES;
use slint::{ComponentHandle, Model, ModelRc};

use super::Request;
use crate::grid::{Card, Grid, Pictures, Shown};
use crate::ui::{App, Section};

pub fn connect(app: &App, requests: Sender<Request>) {
    let weak = app.as_weak();
    let pictures = Pictures::start(Box::new(move |file, decoded| {
        let _ = weak.upgrade_in_event_loop(move |app| {
            let hovered = with_grid(&app, |grid| {
                let hovered = grid
                    .strip_of(&app.get_hover_path())
                    .is_some_and(|strip| strip == file);
                grid.picture_arrived(file.clone(), decoded);
                hovered.then(|| grid.picture(&file))
            });
            if let Some(Some(strip)) = hovered {
                app.set_hover_strip(strip);
            }
        });
    }));
    app.set_strip_frames(i32::try_from(STRIP_FRAMES).unwrap_or(0));
    app.set_rows(ModelRc::from(Rc::new(Grid::new(pictures))));
    app.on_section_changed({
        let app = app.as_weak();
        move || {
            if let Some(app) = app.upgrade() {
                with_grid(&app, |grid| grid.show(shown(&app)));
            }
        }
    });
    app.on_columns_changed({
        let app = app.as_weak();
        move |columns| {
            if let Some(app) = app.upgrade() {
                with_grid(&app, |grid| {
                    grid.set_columns(usize::try_from(columns).unwrap_or(1))
                });
            }
        }
    });
    app.on_set_favorite({
        let app = app.as_weak();
        move |clip, favorite| {
            let Some(app) = app.upgrade() else { return };
            with_grid(&app, |grid| grid.set_favorite(&clip, favorite));
            let _ = requests.send(Request::Favorite(PathBuf::from(clip.as_str()), favorite));
        }
    });
    app.on_hover_clip({
        let app = app.as_weak();
        move |clip| {
            let Some(app) = app.upgrade() else { return };
            let strip = with_grid(&app, |grid| {
                grid.strip_of(&clip).map(|strip| grid.picture(&strip))
            })
            .flatten();
            app.set_hover_path(clip);
            app.set_hover_strip(strip.unwrap_or_default());
        }
    });
}

pub fn show(app: &App, cards: Vec<Card>, today: LocalTime) {
    with_grid(app, |grid| {
        grid.show(shown(app));
        grid.set_columns(usize::try_from(app.get_grid_columns()).unwrap_or(1));
        grid.set_cards(cards, today);
    });
}

/// Shows pictures that were missing and have been made since.
pub fn pictures_changed(app: &App) {
    with_grid(app, Grid::retry_missing);
    if !app.get_hover_path().is_empty() {
        app.invoke_hover_clip(app.get_hover_path());
    }
}

fn shown(app: &App) -> Shown {
    match app.get_section() {
        Section::All => Shown::All,
        Section::Favorites => Shown::Favorites,
        Section::Game => Shown::Game(app.get_section_game().into()),
    }
}

fn with_grid<T>(app: &App, use_grid: impl FnOnce(&Grid) -> T) -> Option<T> {
    let rows = app.get_rows();
    rows.as_any().downcast_ref::<Grid>().map(use_grid)
}
