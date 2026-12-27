use super::Config;
use crate::games::exe_key;

/// The lists of programs in the settings. A program is on one list at most.
impl Config {
    /// Treats a program as a game with this name, also when it had another one.
    pub fn add_game(&mut self, exe: &str, name: &str) {
        self.remove_game(exe);
        self.remove_ignored_app(exe);
        self.games
            .insert(exe.trim().to_owned(), name.trim().to_owned());
    }

    pub fn remove_game(&mut self, exe: &str) {
        let key = exe_key(exe);
        self.games.retain(|listed, _| exe_key(listed) != key);
    }

    /// Never treats a program as a game.
    pub fn add_ignored_app(&mut self, exe: &str) {
        self.remove_game(exe);
        self.remove_ignored_app(exe);
        self.ignored_apps.push(exe.trim().to_owned());
    }

    pub fn remove_ignored_app(&mut self, exe: &str) {
        let key = exe_key(exe);
        self.ignored_apps.retain(|listed| exe_key(listed) != key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_on_one_list_at_most() {
        let mut config = Config::default();
        config.add_game("Game.exe", " My Game ");
        config.add_game("GAME.exe", "Other name");
        assert_eq!(config.games.len(), 1);
        assert_eq!(config.games["GAME.exe"], "Other name");

        config.add_ignored_app("game.EXE");
        assert!(config.games.is_empty());
        config.add_ignored_app("game.exe");
        assert_eq!(config.ignored_apps, ["game.exe"]);

        config.add_game("Game.exe", "My Game");
        assert!(config.ignored_apps.is_empty());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn removing_ignores_case_and_leaves_the_rest() {
        let mut config = Config::default();
        config.add_game("A.exe", "A");
        config.add_game("B.exe", "B");
        config.remove_game("a.EXE");
        config.remove_game("missing.exe");
        assert_eq!(config.games.keys().collect::<Vec<_>>(), ["B.exe"]);
    }
}
