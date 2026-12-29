use std::path::Path;

use super::paths::{PathKey, is_inside};

const SHARED_FOLDERS: [&str; 9] = [
    "program files",
    "program files (x86)",
    "programdata",
    "appdata",
    "local",
    "roaming",
    "users",
    "windows",
    "games",
];

const LAUNCHERS: [&str; 10] = [
    "Battle.net",
    "Ubisoft Connect",
    "EA app",
    "Steam",
    "Epic Games Launcher",
    "GOG GALAXY",
    "Riot Client",
    "HoYoPlay",
    "Overwolf",
    "Xbox",
];

/// Names from the list of installed programs, which most launchers fill in for their games.
#[derive(Debug, Default)]
pub struct InstalledPrograms {
    programs: Vec<(PathKey, String)>,
}

impl InstalledPrograms {
    pub fn add(&mut self, dir: &Path, name: &str) {
        let key = PathKey::new(dir);
        let name = name.trim();
        let launcher = LAUNCHERS.iter().any(|l| l.eq_ignore_ascii_case(name));
        if !name.is_empty() && !launcher && specific(&key) {
            self.programs.push((key, name.to_owned()));
        }
    }

    /// The name of the program whose folder holds `exe`. A folder that several programs
    /// share, like a launcher with more than one game, names none of them.
    pub(crate) fn name_for(&self, exe: &Path) -> Option<&str> {
        let exe = PathKey::new(exe);
        let deepest = self
            .programs
            .iter()
            .filter(|(dir, _)| is_inside(&exe, dir))
            .map(|(dir, _)| dir.len())
            .max()?;
        let mut names = self
            .programs
            .iter()
            .filter(|(dir, _)| dir.len() == deepest && is_inside(&exe, dir))
            .map(|(_, name)| name.as_str());
        let first = names.next()?;
        names
            .all(|other| other.eq_ignore_ascii_case(first))
            .then_some(first)
    }

    pub fn len(&self) -> usize {
        self.programs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }
}

fn specific(dir: &PathKey) -> bool {
    let depth = dir.components().count();
    depth >= 3 && !SHARED_FOLDERS.contains(&dir.file_name())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENSHIN: &str = r"C:\Program Files\HoYoPlay\games\Genshin Impact game\GenshinImpact.exe";

    #[test]
    fn names_a_game_inside_a_program_folder() {
        let mut programs = InstalledPrograms::default();
        programs.add(Path::new(r"C:\Program Files\HoYoPlay"), "Genshin Impact");
        programs.add(Path::new(r"C:\Program Files\Other"), "Other");
        assert_eq!(
            programs.name_for(Path::new(GENSHIN)),
            Some("Genshin Impact")
        );
        assert_eq!(programs.name_for(Path::new(r"D:\Game\game.exe")), None);
    }

    #[test]
    fn a_launcher_does_not_name_its_games() {
        let mut programs = InstalledPrograms::default();
        programs.add(
            Path::new(r"C:\Program Files (x86)\Battle.net"),
            "Battle.net",
        );
        let exe = Path::new(r"C:\Program Files (x86)\Battle.net\Game\Game.exe");
        assert_eq!(programs.name_for(exe), None);
    }

    #[test]
    fn the_deepest_folder_wins() {
        let mut programs = InstalledPrograms::default();
        programs.add(Path::new(r"C:\Program Files\Studio"), "Studio Tools");
        programs.add(
            Path::new(r"C:\Program Files\Studio\Overwatch\"),
            "Overwatch",
        );
        let exe = Path::new(r"C:\Program Files\Studio\Overwatch\Overwatch.exe");
        assert_eq!(programs.name_for(exe), Some("Overwatch"));
    }

    #[test]
    fn a_shared_folder_names_nothing() {
        let mut programs = InstalledPrograms::default();
        programs.add(Path::new(r"C:\Program Files\HoYoPlay"), "Genshin Impact");
        programs.add(
            Path::new(r"c:/program files/hoyoplay/"),
            "Honkai: Star Rail",
        );
        assert_eq!(programs.name_for(Path::new(GENSHIN)), None);
        programs.add(Path::new(r"C:\Program Files\HoYoPlay"), "GENSHIN IMPACT");
        assert_eq!(programs.name_for(Path::new(GENSHIN)), None);
    }

    #[test]
    fn broad_folders_and_empty_names_are_skipped() {
        let mut programs = InstalledPrograms::default();
        programs.add(Path::new(r"C:\Program Files"), "Too broad");
        programs.add(Path::new(r"C:\Games"), "Too broad");
        programs.add(Path::new(r"D:\Games\Games"), "Too broad");
        programs.add(Path::new(r"C:\Users\A\AppData\Local"), "Too broad");
        programs.add(Path::new(r""), "Nothing");
        programs.add(Path::new(r"C:\Program Files\Nameless"), "  ");
        assert!(programs.is_empty());
    }
}
