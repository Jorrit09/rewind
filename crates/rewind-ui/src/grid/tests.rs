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

fn favorites(grid: &Grid) -> Vec<(SharedString, bool)> {
    (0..grid.row_count())
        .filter_map(|row| grid.row_data(row))
        .flat_map(|row| row.cards.iter().collect::<Vec<_>>())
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
    let titles: Vec<SharedString> = (0..grid.row_count())
        .filter_map(|row| grid.row_data(row))
        .flat_map(|row| row.cards.iter().collect::<Vec<_>>())
        .map(|card| card.title)
        .collect();
    assert_eq!(titles[1], "Triple save");
    assert_ne!(titles[0], "Triple save");
}
