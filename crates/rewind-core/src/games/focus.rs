use std::collections::VecDeque;
use std::time::Duration;

use super::Game;
use crate::time::Timestamp;

#[derive(Debug)]
pub struct FocusHistory {
    keep: Duration,
    past: VecDeque<(Game, Timestamp, Timestamp)>,
    current: Option<(Game, Timestamp)>,
}

impl FocusHistory {
    pub fn new(keep: Duration) -> Self {
        Self {
            keep,
            past: VecDeque::new(),
            current: None,
        }
    }

    pub fn set_keep(&mut self, keep: Duration) {
        self.keep = keep;
    }

    pub fn focus(&mut self, game: Option<Game>, at: Timestamp) {
        if let Some((previous, from)) = self.current.take() {
            self.past.push_back((previous, from, at));
        }
        self.current = game.map(|g| (g, at));
        let oldest = at.saturating_sub(self.keep);
        while self.past.front().is_some_and(|(_, _, to)| *to < oldest) {
            self.past.pop_front();
        }
    }

    pub fn main_game(&self, start: Timestamp, end: Timestamp) -> Option<&Game> {
        let current = self.current.as_ref().map(|(game, from)| (game, *from, end));
        let spans = self.past.iter().map(|(game, from, to)| (game, *from, *to));
        let mut totals: Vec<(&Game, Duration)> = Vec::new();
        for (game, from, to) in spans.chain(current) {
            let played = to.min(end).duration_since(from.max(start));
            if played.is_zero() {
                continue;
            }
            match totals.iter_mut().find(|(g, _)| g.name == game.name) {
                Some((g, total)) => {
                    *g = game;
                    *total += played;
                }
                None => totals.push((game, played)),
            }
        }
        totals
            .into_iter()
            .max_by_key(|(_, total)| *total)
            .map(|(game, _)| game)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::games::GameSource;

    fn game(name: &str) -> Option<Game> {
        Some(Game {
            name: name.to_owned(),
            exe: PathBuf::from(format!("C:\\{name}.exe")),
            source: GameSource::Steam,
        })
    }

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_ticks(1_000_000_000).saturating_add(Duration::from_secs(seconds))
    }

    fn history(changes: &[(u64, Option<Game>)]) -> FocusHistory {
        let mut history = FocusHistory::new(Duration::from_secs(45));
        for (seconds, game) in changes {
            history.focus(game.clone(), at(*seconds));
        }
        history
    }

    fn main_game(history: &FocusHistory, start: u64, end: u64) -> Option<&str> {
        history
            .main_game(at(start), at(end))
            .map(|g| g.name.as_str())
    }

    #[test]
    fn nothing_played_means_no_game() {
        assert_eq!(main_game(&history(&[]), 0, 45), None);
        assert_eq!(main_game(&history(&[(0, None)]), 0, 45), None);
    }

    #[test]
    fn the_game_in_focus_counts_until_now() {
        let history = history(&[(0, game("A"))]);
        assert_eq!(main_game(&history, 100, 145), Some("A"));
    }

    #[test]
    fn a_game_left_during_the_clip_still_counts() {
        let history = history(&[(0, game("A")), (40, None)]);
        assert_eq!(main_game(&history, 10, 55), Some("A"));
        assert_eq!(main_game(&history, 41, 86), None);
    }

    #[test]
    fn the_game_played_longest_wins() {
        let history = history(&[(0, game("A")), (40, game("B")), (42, None)]);
        assert_eq!(main_game(&history, 0, 45), Some("A"));
        let history = history_with_return();
        assert_eq!(main_game(&history, 0, 45), Some("A"));
    }

    fn history_with_return() -> FocusHistory {
        history(&[(0, game("A")), (10, game("B")), (25, game("A")), (35, None)])
    }

    #[test]
    fn a_tie_goes_to_the_latest_game() {
        let history = history(&[(0, game("A")), (10, game("B")), (20, None)]);
        assert_eq!(main_game(&history, 0, 30), Some("B"));
    }

    #[test]
    fn old_games_are_forgotten() {
        let history = history(&[(0, game("A")), (10, None), (100, game("B"))]);
        assert_eq!(history.past.len(), 0);
        assert_eq!(main_game(&history, 0, 45), None);
    }
}
