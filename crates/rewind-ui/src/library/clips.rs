use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use rewind_core::naming::{self, LocalTime, safe_name};
use rewind_core::thumbnail::STRIP_FRAMES;
use rewind_platform_windows::date_order;
use slint::{ComponentHandle, Model, ModelRc};

use super::{Request, toast};
use crate::grid::{Card, Grid, Pictures, Shown};
use crate::ui::{App, DateOrder, Days, Playback, Section};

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
            app.global::<Playback>().invoke_list_changed();
        });
    }));
    app.set_strip_frames(i32::try_from(STRIP_FRAMES).unwrap_or(0));
    app.global::<Days>().set_date_order(match date_order() {
        naming::DateOrder::DayMonth => DateOrder::DayMonth,
        naming::DateOrder::MonthDay => DateOrder::MonthDay,
        naming::DateOrder::YearFirst => DateOrder::YearFirst,
    });
    app.set_rows(ModelRc::from(Rc::new(Grid::new(pictures))));
    app.on_section_changed({
        let app = app.as_weak();
        move || {
            if let Some(app) = app.upgrade() {
                change_grid(&app, |grid| grid.show(shown(&app)));
            }
        }
    });
    app.on_columns_changed({
        let app = app.as_weak();
        move |columns| {
            if let Some(app) = app.upgrade() {
                change_grid(&app, |grid| {
                    grid.set_columns(usize::try_from(columns).unwrap_or(1))
                });
            }
        }
    });
    app.on_set_favorite({
        let app = app.as_weak();
        let requests = requests.clone();
        move |clip, favorite| {
            let Some(app) = app.upgrade() else { return };
            change_grid(&app, |grid| grid.set_favorite(&clip, favorite));
            let _ = requests.send(Request::Favorite(PathBuf::from(clip.as_str()), favorite));
        }
    });
    app.on_rename_clip({
        let app = app.as_weak();
        let requests = requests.clone();
        move |clip, name| {
            let Some(app) = app.upgrade() else { return };
            if name.trim().is_empty() {
                return;
            }
            let name = safe_name(&name);
            change_grid(&app, |grid| grid.set_title(&clip, &name));
            let _ = requests.send(Request::Rename(PathBuf::from(clip.as_str()), name));
        }
    });
    app.on_show_in_folder({
        let requests = requests.clone();
        move |clip| {
            let _ = requests.send(Request::ShowInFolder(PathBuf::from(clip.as_str())));
        }
    });
    app.on_trash_clip({
        let app = app.as_weak();
        let requests = requests.clone();
        move |clip| {
            let Some(app) = app.upgrade() else { return };
            let mut removed = None;
            change_grid(&app, |grid| removed = grid.remove(&clip));
            if let Some((title, poster)) = removed {
                let _ = requests.send(Request::Trash(PathBuf::from(clip.as_str())));
                toast::trashed(&app, clip, title, poster);
            }
        }
    });
    app.on_restore_clip(move |clip| {
        let _ = requests.send(Request::Restore(PathBuf::from(clip.as_str())));
    });
    app.on_watch_clip({
        let app = app.as_weak();
        move |clip| {
            let Some(app) = app.upgrade() else { return };
            let listed = with_grid(&app, |grid| {
                grid.place_of(Path::new(clip.as_str()), Path::new(""))
            });
            if listed.flatten().is_none() {
                app.set_section(Section::All);
                change_grid(&app, |grid| grid.show(Shown::All));
            }
            app.global::<Playback>().invoke_play(clip);
        }
    });
    app.on_top_row_changed({
        let app = app.as_weak();
        move |row| {
            if let Some(app) = app.upgrade() {
                change_grid(&app, |grid| {
                    grid.set_top_row(usize::try_from(row).unwrap_or(0))
                });
            }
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
    change_grid(app, |grid| {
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

/// Changes the grid and then shows the day heading that is now at the top.
fn change_grid(app: &App, change: impl FnOnce(&Grid)) {
    if let Some(sticky) = with_grid(app, |grid| {
        change(grid);
        grid.sticky()
    }) {
        app.set_sticky_row(sticky);
    }
    app.global::<Playback>().invoke_list_changed();
}

pub fn with_grid<T>(app: &App, use_grid: impl FnOnce(&Grid) -> T) -> Option<T> {
    let rows = app.get_rows();
    rows.as_any().downcast_ref::<Grid>().map(use_grid)
}
