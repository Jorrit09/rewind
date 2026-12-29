use super::*;

const NOON: LocalTime = LocalTime {
    year: 2026,
    month: 12,
    day: 21,
    hour: 12,
    minute: 0,
    second: 0,
};

fn on(day: u8) -> Option<LocalTime> {
    Some(LocalTime { day, ..NOON })
}

fn card(day: Option<LocalTime>) -> Card {
    named(day, "clip.mp4")
}

fn named(day: Option<LocalTime>, clip: &str) -> Card {
    Card {
        clip: PathBuf::from(clip),
        game: Some("Game".to_owned()),
        title: "clip".into(),
        details: SharedString::default(),
        details_in_game: SharedString::default(),
        details_without_size: SharedString::default(),
        duration: SharedString::default(),
        seconds: 0.0,
        favorite: false,
        poster: PathBuf::from("poster.jpg"),
        strip: PathBuf::from("strip.jpg"),
        day,
    }
}

#[test]
fn cards_are_grouped_by_day_and_split_into_rows() {
    let cards: Vec<Card> = [on(21), on(21), on(21), on(20), None]
        .into_iter()
        .map(card)
        .collect();
    assert_eq!(
        rows(&cards, 2),
        vec![
            Row::Day(on(21)),
            Row::Cards(0..2),
            Row::Cards(2..3),
            Row::Day(on(20)),
            Row::Cards(3..4),
            Row::Day(None),
            Row::Cards(4..5),
        ]
    );
    assert_eq!(rows(&cards, 6).len(), 6);
    assert!(rows(&[], 3).is_empty());
}

#[test]
fn a_day_later_in_the_same_day_is_still_the_same_day() {
    let morning = Some(LocalTime { hour: 1, ..NOON });
    assert_eq!(rows(&[card(on(21)), card(morning)], 4).len(), 2);
}

#[test]
fn headings_name_today_and_yesterday() {
    assert_eq!(heading(on(21), on(21)), (TODAY, None));
    assert_eq!(heading(on(20), on(21)), (YESTERDAY, None));
    assert_eq!(heading(on(1), on(21)), (THIS_YEAR, on(1)));
    let last_year = Some(LocalTime { year: 2025, ..NOON });
    assert_eq!(heading(last_year, on(21)), (EARLIER_YEAR, last_year));
    let new_year = Some(LocalTime {
        year: 2027,
        month: 1,
        day: 1,
        ..NOON
    });
    let new_years_eve = Some(LocalTime {
        month: 12,
        day: 31,
        ..NOON
    });
    assert_eq!(heading(new_years_eve, new_year), (YESTERDAY, None));
    assert_eq!(heading(None, on(21)), (UNKNOWN_DAY, None));
    assert_eq!(heading(on(1), None), (UNKNOWN_DAY, None));
}

#[test]
fn shown_picks_the_cards_of_a_section() {
    let mut favorite = card(on(21));
    favorite.favorite = true;
    let mut other = card(on(21));
    other.game = None;
    let cards = [card(on(21)), favorite, other];
    let count = |shown: Shown| cards.iter().filter(|card| shown.includes(card)).count();
    assert_eq!(count(Shown::All), 3);
    assert_eq!(count(Shown::Favorites), 1);
    assert_eq!(count(Shown::Game("Game".to_owned())), 2);
    assert_eq!(count(Shown::Game("Other".to_owned())), 0);
}

fn grid(cards: Vec<Card>) -> Grid {
    let grid = Grid::new(Pictures::start(Box::new(|_, _| {})));
    grid.set_columns(2);
    grid.set_cards(cards, NOON);
    grid
}

fn shown_cards(grid: &Grid) -> Vec<ClipCard> {
    (0..grid.row_count())
        .filter_map(|row| grid.row_data(row))
        .flat_map(|row| row.cards.iter().collect::<Vec<_>>())
        .collect()
}

fn favorites(grid: &Grid) -> Vec<(SharedString, bool)> {
    shown_cards(grid)
        .into_iter()
        .map(|card| (card.path, card.favorite))
        .collect()
}

#[test]
fn a_favorite_shows_at_once_on_its_card() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(21), "b.mp4")]);
    grid.set_favorite("b.mp4", true);
    assert_eq!(
        favorites(&grid),
        vec![("a.mp4".into(), false), ("b.mp4".into(), true)]
    );
    grid.set_favorite("missing.mp4", true);
    assert_eq!(favorites(&grid).len(), 2);
}

#[test]
fn removing_a_favorite_in_favorites_takes_its_card_away() {
    let mut first = named(on(21), "a.mp4");
    first.favorite = true;
    let grid = grid(vec![first, named(on(21), "b.mp4")]);
    grid.show(Shown::Favorites);
    assert_eq!(favorites(&grid), vec![("a.mp4".into(), true)]);
    grid.set_favorite("a.mp4", false);
    assert_eq!(grid.row_count(), 0);
    grid.show(Shown::All);
    assert_eq!(favorites(&grid).len(), 2);
}

#[test]
fn the_library_confirming_a_favorite_keeps_it() {
    let grid = grid(vec![named(on(21), "a.mp4")]);
    grid.set_favorite("a.mp4", true);
    let mut stored = named(on(21), "a.mp4");
    stored.favorite = true;
    grid.set_cards(vec![stored], NOON);
    assert_eq!(favorites(&grid), vec![("a.mp4".into(), true)]);
}

#[test]
fn a_new_name_shows_at_once_on_its_card() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(21), "b.mp4")]);
    grid.set_title("b.mp4", "Triple save");
    let titles: Vec<SharedString> = shown_cards(&grid)
        .into_iter()
        .map(|card| card.title)
        .collect();
    assert_eq!(titles[1], "Triple save");
    assert_ne!(titles[0], "Triple save");
}

#[test]
fn a_removed_clip_leaves_at_once_with_its_title() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(20), "b.mp4")]);
    let (title, _) = grid.remove("a.mp4").unwrap();
    assert_eq!(title, "clip");
    assert_eq!(shown_cards(&grid).len(), 1);
    assert_eq!(grid.row_count(), 2);
    assert!(grid.remove("a.mp4").is_none());
}

#[test]
fn a_changed_card_updates_in_the_model_its_row_handed_out() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(21), "b.mp4")]);
    let cards = grid.row_data(1).unwrap().cards;
    grid.set_title("b.mp4", "Triple save");
    let mut renamed = named(on(21), "b (2).mp4");
    renamed.title = "b (2)".into();
    let later = LocalTime { minute: 5, ..NOON };
    grid.set_cards(vec![named(on(21), "a.mp4"), renamed], later);
    assert_eq!(grid.row_data(1).unwrap().cards, cards);
    assert_eq!(cards.row_data(1).unwrap().title, "b (2)");
}

#[test]
fn a_game_view_leaves_the_game_out_of_the_details() {
    let mut clip = card(on(21));
    clip.details = "12:00 · Game · 5 MB".into();
    clip.details_in_game = "12:00 · 5 MB".into();
    let grid = grid(vec![clip]);
    assert_eq!(shown_cards(&grid)[0].details, "12:00 · Game · 5 MB");
    grid.show(Shown::Game("Game".to_owned()));
    assert_eq!(shown_cards(&grid)[0].details, "12:00 · 5 MB");
}

#[test]
fn the_sticky_heading_is_the_day_of_the_top_row() {
    let rows = [
        Row::Day(on(21)),
        Row::Cards(0..2),
        Row::Cards(2..4),
        Row::Day(on(20)),
        Row::Cards(4..5),
    ];
    let days: Vec<_> = (0..7).map(|top| sticky_row(&rows, top)).collect();
    assert_eq!(
        days,
        [
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            Some(3),
            Some(3),
            Some(3)
        ]
    );
    assert_eq!(sticky_row(&[], 0), None);
}

#[test]
fn only_a_grid_with_clips_has_a_sticky_heading() {
    assert_eq!(grid(Vec::new()).sticky().kind, CARD_ROW);
    assert_eq!(grid(vec![card(on(21))]).sticky().kind, TODAY);
}

#[test]
fn only_rows_that_the_list_shows_are_kept() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(20), "b.mp4")]);
    let shown = grid.row_data(1).unwrap();
    drop(grid.row_data(3).unwrap());
    assert!(grid.model_of_row(1).is_some());
    assert!(grid.model_of_row(3).is_none());
    grid.set_title("a.mp4", "new");
    assert_eq!(shown.cards.row_data(0).unwrap().title, "new");
    grid.set_title("b.mp4", "other");
    assert_eq!(
        grid.row_data(3).unwrap().cards.row_data(0).unwrap().title,
        "other"
    );
}

#[test]
fn every_copy_of_a_clip_gets_its_picture() {
    let grid = grid(vec![named(on(21), "a.mp4"), named(on(20), "a copy.mp4")]);
    let rows = [grid.row_data(1).unwrap(), grid.row_data(3).unwrap()];
    let poster = grid.at_place(0).unwrap().poster;
    let picture = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(16, 9);
    grid.picture_arrived(poster, Some(picture));
    for row in rows {
        assert_eq!(row.cards.row_data(0).unwrap().poster.size().width, 16);
    }
}
