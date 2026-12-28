mod focus;
mod launchers;
mod name;
mod paths;
mod programs;
mod vdf;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::platform::{MonitorId, ProcessId, WindowId};

pub use focus::FocusHistory;
pub use launchers::{InstalledGame, Launchers};
pub use paths::{PathKey, is_inside};
pub use programs::InstalledPrograms;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub exe: PathBuf,
    pub source: GameSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusedGame {
    pub game: Game,
    pub monitor: Option<MonitorId>,
    pub runs_as_admin: bool,
    pub window: WindowId,
    pub process: ProcessId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSource {
    Manual,
    Steam,
    Epic,
    WindowsGameList,
    Fullscreen,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Signals {
    pub in_windows_game_list: bool,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GameRules {
    names: Vec<(String, String)>,
    ignored: Vec<String>,
}

impl GameRules {
    pub fn new(games: &BTreeMap<String, String>, ignored: &[String]) -> Self {
        Self {
            names: games
                .iter()
                .map(|(exe, name)| (exe_key(exe), name.trim().to_owned()))
                .collect(),
            ignored: ignored.iter().map(|exe| exe_key(exe)).collect(),
        }
    }

    fn name_for(&self, exe: &str) -> Option<&str> {
        self.names
            .iter()
            .find(|(key, _)| key == exe)
            .map(|(_, name)| name.as_str())
    }

    fn is_ignored(&self, exe: &str) -> bool {
        self.ignored.iter().any(|key| key == exe)
    }
}

/// The part of a program that names it in the settings: its file name, in lower case.
pub fn exe_key(exe: &str) -> String {
    PathKey::new(Path::new(exe.trim())).file_name().to_owned()
}

/// A readable name for a program of which only the file is known.
pub fn name_from_exe(exe: &str) -> String {
    let stem = Path::new(exe.trim()).file_stem().unwrap_or_default();
    name::from_file_stem(&stem.to_string_lossy())
}

pub fn identify(
    exe: &Path,
    signals: Signals,
    launchers: &Launchers,
    programs: &InstalledPrograms,
    rules: &GameRules,
    describe: impl FnOnce() -> Option<String>,
) -> Option<Game> {
    let key = PathKey::new(exe);
    let file = key.file_name();
    if file.is_empty() || rules.is_ignored(file) {
        return None;
    }
    let game = |name: &str, source| Game {
        name: name.to_owned(),
        exe: exe.to_owned(),
        source,
    };
    if let Some(name) = rules.name_for(file) {
        return Some(game(name, GameSource::Manual));
    }
    if let Some(found) = launchers.find(exe) {
        return Some(game(&found.name, found.source));
    }
    let source = if signals.in_windows_game_list {
        GameSource::WindowsGameList
    } else if signals.fullscreen {
        GameSource::Fullscreen
    } else {
        return None;
    };
    let name = programs
        .name_for(exe)
        .map(str::to_owned)
        .or_else(describe)
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .or_else(|| exe.to_str().map(name_from_exe))?;
    Some(game(&name, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(games: &[(&str, &str)], ignored: &[&str]) -> GameRules {
        let games = games
            .iter()
            .map(|(e, n)| ((*e).to_owned(), (*n).to_owned()))
            .collect();
        let ignored: Vec<String> = ignored.iter().map(|s| (*s).to_owned()).collect();
        GameRules::new(&games, &ignored)
    }

    fn steam() -> Launchers {
        let mut launchers = Launchers::default();
        launchers.add(InstalledGame {
            name: "Rocket League".to_owned(),
            dir: PathBuf::from(r"C:\Steam\steamapps\common\rocketleague"),
            source: GameSource::Steam,
        });
        launchers
    }

    const ROCKET: &str = "C:\\Steam\\steamapps\\common\\rocketleague\\Binaries\\RocketLeague.exe";
    const FULL: Signals = Signals {
        in_windows_game_list: false,
        fullscreen: true,
    };
    const LISTED: Signals = Signals {
        in_windows_game_list: true,
        fullscreen: false,
    };

    fn name(game: Option<Game>) -> Option<(String, GameSource)> {
        game.map(|g| (g.name, g.source))
    }

    #[test]
    fn launcher_name_wins_over_signals() {
        let game = identify(
            Path::new(ROCKET),
            FULL,
            &steam(),
            &InstalledPrograms::default(),
            &GameRules::default(),
            || Some("Ignored".to_owned()),
        );
        assert_eq!(
            name(game),
            Some(("Rocket League".to_owned(), GameSource::Steam))
        );
    }

    #[test]
    fn manual_rules_win_and_ignore_is_respected() {
        let manual = rules(&[("rocketleague.EXE", " RL ")], &[]);
        let game = identify(
            Path::new(ROCKET),
            Signals::default(),
            &steam(),
            &InstalledPrograms::default(),
            &manual,
            || None,
        );
        assert_eq!(name(game), Some(("RL".to_owned(), GameSource::Manual)));

        let ignore = rules(
            &[("RocketLeague.exe", "RL")],
            &["C:\\any\\RocketLeague.exe"],
        );
        assert_eq!(
            identify(
                Path::new(ROCKET),
                FULL,
                &steam(),
                &InstalledPrograms::default(),
                &ignore,
                || None
            ),
            None
        );
    }

    #[test]
    fn signals_name_from_description_then_file() {
        let exe = Path::new("D:\\Games\\Hell Let Loose\\HLL.exe");
        let none = GameRules::default();
        let empty = Launchers::default();
        assert_eq!(
            name(identify(
                exe,
                LISTED,
                &empty,
                &InstalledPrograms::default(),
                &none,
                || Some(" Hell Let Loose ".to_owned())
            )),
            Some(("Hell Let Loose".to_owned(), GameSource::WindowsGameList))
        );
        assert_eq!(
            name(identify(
                exe,
                FULL,
                &empty,
                &InstalledPrograms::default(),
                &none,
                || Some("  ".to_owned())
            )),
            Some(("HLL".to_owned(), GameSource::Fullscreen))
        );
    }

    #[test]
    fn ordinary_apps_are_not_games() {
        let mut described = false;
        let game = identify(
            Path::new("C:\\Windows\\explorer.exe"),
            Signals::default(),
            &steam(),
            &InstalledPrograms::default(),
            &GameRules::default(),
            || {
                described = true;
                None
            },
        );
        assert_eq!(game, None);
        assert!(!described);
        assert_eq!(
            identify(
                Path::new(""),
                FULL,
                &steam(),
                &InstalledPrograms::default(),
                &GameRules::default(),
                || { None }
            ),
            None
        );
    }

    #[test]
    fn a_file_name_alone_still_works() {
        let manual = rules(&[("Game.exe", "My Game")], &[]);
        let game = identify(
            Path::new("Game.exe"),
            Signals::default(),
            &steam(),
            &InstalledPrograms::default(),
            &manual,
            || None,
        );
        assert_eq!(name(game), Some(("My Game".to_owned(), GameSource::Manual)));
    }
}
