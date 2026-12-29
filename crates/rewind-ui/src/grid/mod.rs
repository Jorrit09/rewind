mod pictures;
mod text;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use rewind_core::naming::LocalTime;
use rewind_core::thumbnail::Thumbnails;
use rewind_library::Clip;
use slint::{Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::format::size_text;
use crate::ui::{ClipCard, GridRow};
pub use pictures::{Decoded, Pictures, decode};
use text::details_text;
pub use text::duration_text;

const CARD_ROW: i32 = -1;
const TODAY: i32 = 0;
const YESTERDAY: i32 = 1;
const THIS_YEAR: i32 = 2;
const EARLIER_YEAR: i32 = 3;
const UNKNOWN_DAY: i32 = 4;

/// What a card shows, worked out away from the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub clip: PathBuf,
    pub game: Option<String>,
    pub title: SharedString,
    pub details: SharedString,
    pub details_in_game: SharedString,
    pub details_without_size: SharedString,
    pub duration: SharedString,
    pub seconds: f32,
    pub favorite: bool,
    pub poster: PathBuf,
    pub strip: PathBuf,
    pub day: Option<LocalTime>,
}

impl Card {
    pub fn new(clip: &Clip, thumbnails_dir: &Path, local: Option<LocalTime>) -> Self {
        let Thumbnails { poster, strip } = clip.thumbnails(thumbnails_dir);
        let duration = clip.video.as_ref().map(|video| video.duration);
        let size = size_text(clip.size);
        Self {
            clip: clip.path.clone(),
            game: clip.game.clone(),
            title: clip.name.as_str().into(),
            details: details_text(local, clip.game.as_deref(), Some(&size)).into(),
            details_in_game: details_text(local, None, Some(&size)).into(),
            details_without_size: details_text(local, clip.game.as_deref(), None).into(),
            duration: duration.map(duration_text).unwrap_or_default().into(),
            seconds: duration.map_or(0.0, |d| d.as_secs_f32()),
            favorite: clip.favorite,
            poster,
            strip,
            day: local,
        }
    }
}

/// Which clips the grid shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    All,
    Favorites,
    Game(String),
}

impl Shown {
    fn includes(&self, card: &Card) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => card.favorite,
            Self::Game(game) => card.game.as_deref() == Some(game),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Option<LocalTime>),
    Cards(Range<usize>),
}

/// The clips as rows of days and cards, so the list view only builds what is in view.
pub struct Grid {
    all: RefCell<Vec<Card>>,
    shown: RefCell<Shown>,
    cards: RefCell<Vec<Card>>,
    rows: RefCell<Vec<Row>>,
    columns: Cell<usize>,
    today: Cell<Option<LocalTime>>,
    top_row: Cell<usize>,
    /// The card models handed out per row, so a changed card updates in place. Only the list
    /// keeps them, so the pictures of rows out of view are let go.
    row_cards: RefCell<Vec<Weak<VecModel<ClipCard>>>>,
    pictures: Pictures,
    notify: ModelNotify,
}

impl Grid {
    pub fn new(pictures: Pictures) -> Self {
        Self {
            all: RefCell::default(),
            shown: RefCell::new(Shown::All),
            cards: RefCell::default(),
            rows: RefCell::default(),
            columns: Cell::new(1),
            today: Cell::new(None),
            top_row: Cell::new(0),
            row_cards: RefCell::default(),
            pictures,
            notify: ModelNotify::default(),
        }
    }

    pub fn set_cards(&self, cards: Vec<Card>, today: LocalTime) {
        *self.all.borrow_mut() = cards;
        let day_number = |day: Option<LocalTime>| day.map(|d| d.day_number());
        let new_day = day_number(self.today.replace(Some(today))) != day_number(Some(today));
        self.rebuild(new_day);
    }

    pub fn show(&self, shown: Shown) {
        if self.shown.replace(shown.clone()) != shown {
            self.rebuild(true);
        }
    }

    pub fn set_columns(&self, columns: usize) {
        let columns = columns.max(1);
        if self.columns.replace(columns) != columns {
            self.rebuild(false);
        }
    }

    /// The list says which row is at its top.
    pub fn set_top_row(&self, row: usize) {
        self.top_row.set(row);
    }

    /// The heading of the day at the top of the list, or a card row when there is none.
    pub fn sticky(&self) -> GridRow {
        sticky_row(&self.rows.borrow(), self.top_row.get())
            .and_then(|row| self.row_data(row))
            .unwrap_or(GridRow {
                kind: CARD_ROW,
                ..GridRow::default()
            })
    }

    /// Marks a clip as a favorite or not right away, before the library has stored it.
    pub fn set_favorite(&self, clip: &str, favorite: bool) {
        self.change_card(clip, |card| card.favorite = favorite);
        if *self.shown.borrow() == Shown::Favorites {
            self.rebuild(false);
        }
    }

    pub fn set_title(&self, clip: &str, title: &str) {
        self.change_card(clip, |card| card.title = title.into());
    }

    /// Takes a clip out right away, before its file is gone, and returns its title and picture.
    pub fn remove(&self, clip: &str) -> Option<(SharedString, Image)> {
        let index = self
            .all
            .borrow()
            .iter()
            .position(|card| card.clip.as_os_str() == clip)?;
        let card = self.all.borrow_mut().remove(index);
        self.rebuild(false);
        Some((card.title, self.pictures.get(&card.poster)))
    }

    /// The place in the shown list of a clip, which keeps its poster when it gets another name.
    pub fn place_of(&self, clip: &Path, poster: &Path) -> Option<usize> {
        find(&self.cards.borrow(), clip, poster)
    }

    /// A clip by its place in the shown list.
    pub fn at_place(&self, place: usize) -> Option<Card> {
        self.cards.borrow().get(place).cloned()
    }

    /// A clip that may not be in the shown list any more.
    pub fn card_of(&self, clip: &Path, poster: &Path) -> Option<Card> {
        let all = self.all.borrow();
        find(&all, clip, poster).and_then(|index| all.get(index).cloned())
    }

    /// How the day of a clip is named: the kind of heading and the date in it.
    pub fn day_of(&self, card: &Card) -> (i32, Option<LocalTime>) {
        heading(card.day, self.today.get())
    }

    fn change_card(&self, clip: &str, change: impl Fn(&mut Card)) {
        let is_clip = |card: &&mut Card| card.clip.as_os_str() == clip;
        if let Some(card) = self.all.borrow_mut().iter_mut().find(is_clip) {
            change(card);
        }
        let shown = self.cards.borrow_mut().iter_mut().position(|card| {
            let found = card.clip.as_os_str() == clip;
            if found {
                change(card);
            }
            found
        });
        if let Some(index) = shown {
            self.refresh_card(index);
        }
    }

    /// Updates a card in the model its row handed out; false when the row has none yet.
    fn refresh_card(&self, index: usize) -> bool {
        let Some(row) = self.row_of_card(index) else {
            return false;
        };
        let Some(Row::Cards(range)) = self.rows.borrow().get(row).cloned() else {
            return false;
        };
        let model = self.model_of_row(row);
        match (model, self.cards.borrow().get(index)) {
            (Some(model), Some(card)) => {
                model.set_row_data(index - range.start, self.card_data(card));
                true
            }
            _ => false,
        }
    }

    pub fn strip_of(&self, clip: &str) -> Option<PathBuf> {
        let cards = self.cards.borrow();
        let card = cards.iter().find(|card| card.clip.as_os_str() == clip)?;
        Some(card.strip.clone())
    }

    pub fn picture(&self, file: &Path) -> Image {
        self.pictures.get(file)
    }

    pub fn picture_arrived(&self, file: PathBuf, decoded: Decoded) {
        self.pictures.arrived(file.clone(), decoded);
        self.refresh_poster(&file);
    }

    /// Asks again for the pictures that were missing, as some may have been made since.
    pub fn retry_missing(&self) {
        for file in self.pictures.retry() {
            self.refresh_poster(&file);
        }
    }

    /// Builds the rows again; unless `headings_changed`, only rows whose cards changed are redrawn.
    fn rebuild(&self, headings_changed: bool) {
        let shown = self.shown.borrow();
        let cards: Vec<Card> = self
            .all
            .borrow()
            .iter()
            .filter(|card| shown.includes(card))
            .cloned()
            .collect();
        let rows = rows(&cards, self.columns.get());
        let old_cards = self.cards.replace(cards);
        let old_rows = self.rows.replace(rows);
        if headings_changed || old_rows != *self.rows.borrow() {
            self.top_row.set(0);
            self.row_cards.borrow_mut().clear();
            self.notify.reset();
            return;
        }
        let changed: Vec<usize> = {
            let cards = self.cards.borrow();
            (0..cards.len())
                .filter(|&index| cards.get(index) != old_cards.get(index))
                .collect()
        };
        for index in changed {
            if !self.refresh_card(index)
                && let Some(row) = self.row_of_card(index)
            {
                self.notify.row_changed(row);
            }
        }
    }

    /// Copies of a clip have the same poster.
    fn refresh_poster(&self, poster: &Path) {
        let cards: Vec<usize> = {
            let cards = self.cards.borrow();
            let same = cards.iter().enumerate().filter(|(_, c)| c.poster == poster);
            same.map(|(index, _)| index).collect()
        };
        for index in cards {
            self.refresh_card(index);
        }
    }

    fn row_of_card(&self, index: usize) -> Option<usize> {
        self.rows
            .borrow()
            .iter()
            .position(|row| matches!(row, Row::Cards(range) if range.contains(&index)))
    }

    fn model_of_row(&self, row: usize) -> Option<Rc<VecModel<ClipCard>>> {
        self.row_cards.borrow().get(row).and_then(Weak::upgrade)
    }

    fn cards_of_row(&self, row: usize, range: Range<usize>) -> Rc<VecModel<ClipCard>> {
        if let Some(model) = self.model_of_row(row) {
            return model;
        }
        let shown: Vec<ClipCard> = self
            .cards
            .borrow()
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|card| self.card_data(card))
            .collect();
        let model = Rc::new(VecModel::from(shown));
        let mut models = self.row_cards.borrow_mut();
        if models.len() <= row {
            models.resize(row + 1, Weak::new());
        }
        models[row] = Rc::downgrade(&model);
        model
    }

    fn card_data(&self, card: &Card) -> ClipCard {
        ClipCard {
            path: card.clip.to_string_lossy().as_ref().into(),
            title: card.title.clone(),
            details: match *self.shown.borrow() {
                Shown::Game(_) => card.details_in_game.clone(),
                _ => card.details.clone(),
            },
            duration: card.duration.clone(),
            seconds: card.seconds,
            favorite: card.favorite,
            poster: self.pictures.get(&card.poster),
        }
    }
}

impl Model for Grid {
    type Data = GridRow;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row_index: usize) -> Option<GridRow> {
        let row = self.rows.borrow().get(row_index)?.clone();
        Some(match row {
            Row::Day(day) => {
                let (kind, date) = heading(day, self.today.get());
                GridRow {
                    kind,
                    day: date.map_or(0, |d| i32::from(d.day)),
                    month: date.map_or(0, |d| i32::from(d.month)),
                    year: date.map_or(0, |d| i32::from(d.year)),
                    cards: ModelRc::default(),
                }
            }
            Row::Cards(range) => GridRow {
                kind: CARD_ROW,
                day: 0,
                month: 0,
                year: 0,
                cards: ModelRc::from(self.cards_of_row(row_index, range)),
            },
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn find(cards: &[Card], clip: &Path, poster: &Path) -> Option<usize> {
    let by = |same: &dyn Fn(&Card) -> bool| cards.iter().position(same);
    by(&|card| card.clip == clip).or_else(|| by(&|card| card.poster == poster))
}

/// The day the row at the top of the list belongs to; while a day's own heading is at the top,
/// the day before stays, so the heading is never shown twice.
fn sticky_row(rows: &[Row], top: usize) -> Option<usize> {
    let is_day = |row: &Row| matches!(row, Row::Day(_));
    let top = top.min(rows.len().checked_sub(1)?);
    let last = if top > 0 && is_day(&rows[top]) {
        top - 1
    } else {
        top
    };
    rows[..=last].iter().rposition(is_day)
}

fn rows(cards: &[Card], columns: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut start = 0;
    while start < cards.len() {
        let day = cards[start].day.map(|d| d.day_number());
        let end = cards[start..]
            .iter()
            .position(|card| card.day.map(|d| d.day_number()) != day)
            .map_or(cards.len(), |offset| start + offset);
        rows.push(Row::Day(cards[start].day));
        let mut from = start;
        while from < end {
            let to = (from + columns).min(end);
            rows.push(Row::Cards(from..to));
            from = to;
        }
        start = end;
    }
    rows
}

fn heading(day: Option<LocalTime>, today: Option<LocalTime>) -> (i32, Option<LocalTime>) {
    let (Some(day), Some(today)) = (day, today) else {
        return (UNKNOWN_DAY, None);
    };
    match today.day_number() - day.day_number() {
        0 => (TODAY, None),
        1 => (YESTERDAY, None),
        _ if day.year == today.year => (THIS_YEAR, Some(day)),
        _ => (EARLIER_YEAR, Some(day)),
    }
}

#[cfg(test)]
mod tests;
