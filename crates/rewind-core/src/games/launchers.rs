use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::GameSource;
use super::paths::{PathKey, is_inside};
use super::vdf::{self, Vdf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledGame {
    pub name: String,
    pub dir: PathBuf,
    pub source: GameSource,
}

#[derive(Debug, Default)]
pub struct Launchers {
    games: Vec<(PathKey, InstalledGame)>,
}

impl Launchers {
    pub fn scan_steam(&mut self, steam_root: &Path) {
        let mut libraries = vec![steam_root.to_owned()];
        if let Some(root) = read_vdf(&steam_root.join("steamapps").join("libraryfolders.vdf"))
            && let Some(folders) = root.get("libraryfolders")
        {
            for (_, folder) in folders.entries() {
                if let Some(path) = folder.get("path").and_then(Vdf::text) {
                    let path = PathBuf::from(path);
                    if !libraries
                        .iter()
                        .any(|l| PathKey::new(l) == PathKey::new(&path))
                    {
                        libraries.push(path);
                    }
                }
            }
        }
        for library in libraries {
            self.scan_steam_library(&library.join("steamapps"));
        }
    }

    fn scan_steam_library(&mut self, steamapps: &Path) {
        let Ok(entries) = fs::read_dir(steamapps) else {
            return;
        };
        for entry in entries.flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            if !(file.starts_with("appmanifest_") && file.ends_with(".acf")) {
                continue;
            }
            let Some(app) = read_vdf(&entry.path()) else {
                continue;
            };
            let Some(app) = app.get("AppState") else {
                continue;
            };
            let (Some(name), Some(dir)) = (
                app.get("name").and_then(Vdf::text),
                app.get("installdir").and_then(Vdf::text),
            ) else {
                continue;
            };
            if dir.is_empty() {
                continue;
            }
            self.add(InstalledGame {
                name: name.to_owned(),
                dir: steamapps.join("common").join(dir),
                source: GameSource::Steam,
            });
        }
    }

    pub fn scan_epic(&mut self, manifest_dir: &Path) {
        let Ok(entries) = fs::read_dir(manifest_dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry
                .path()
                .extension()
                .is_none_or(|e| !e.eq_ignore_ascii_case("item"))
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(item) = serde_json::from_str::<EpicItem>(&text) else {
                continue;
            };
            if item.incomplete || item.display_name.is_empty() || item.install_location.is_empty() {
                continue;
            }
            self.add(InstalledGame {
                name: item.display_name,
                dir: PathBuf::from(item.install_location),
                source: GameSource::Epic,
            });
        }
    }

    pub fn find(&self, exe: &Path) -> Option<&InstalledGame> {
        let exe = PathKey::new(exe);
        self.games
            .iter()
            .filter(|(dir, _)| is_inside(&exe, dir))
            .max_by_key(|(dir, _)| dir.len())
            .map(|(_, game)| game)
    }

    pub fn len(&self) -> usize {
        self.games.len()
    }

    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }

    pub(super) fn add(&mut self, game: InstalledGame) {
        let key = PathKey::new(&game.dir);
        if !key.is_empty() {
            self.games.push((key, game));
        }
    }
}

#[derive(Deserialize)]
struct EpicItem {
    #[serde(rename = "DisplayName", default)]
    display_name: String,
    #[serde(rename = "InstallLocation", default)]
    install_location: String,
    #[serde(rename = "bIsIncompleteInstall", default)]
    incomplete: bool,
}

fn read_vdf(path: &Path) -> Option<Vdf> {
    let bytes = fs::read(path).ok()?;
    vdf::parse(&String::from_utf8_lossy(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn manifest(name: &str, dir: &str) -> String {
        format!("\"AppState\"\n{{\n\t\"name\"\t\"{name}\"\n\t\"installdir\"\t\"{dir}\"\n}}\n")
    }

    #[test]
    fn finds_steam_games_in_every_library() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Steam");
        let second = temp.path().join("Second Library");
        write(
            &root.join("steamapps/libraryfolders.vdf"),
            &format!(
                "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"{}\" }} }}",
                root.display().to_string().replace('\\', "\\\\"),
                second.display().to_string().replace('\\', "\\\\"),
            ),
        );
        write(
            &root.join("steamapps/appmanifest_252950.acf"),
            &manifest("Rocket League", "rocketleague"),
        );
        write(
            &second.join("steamapps/appmanifest_1.acf"),
            &manifest("ARK: Survival Ascended", "ARK Survival Ascended"),
        );
        write(&second.join("steamapps/appmanifest_2.acf"), "broken {");
        write(
            &second.join("steamapps/appmanifest_3.acf"),
            &manifest("No Dir", ""),
        );
        write(
            &second.join("steamapps/notes.txt"),
            &manifest("Ignored", "x"),
        );

        let mut launchers = Launchers::default();
        launchers.scan_steam(&root);
        assert_eq!(launchers.len(), 2);

        let rocket = root.join("steamapps/common/rocketleague/Binaries/Win64/RocketLeague.exe");
        let found = launchers.find(&rocket).unwrap();
        assert_eq!(found.name, "Rocket League");
        assert_eq!(found.source, GameSource::Steam);

        let ark = second.join("steamapps/common/ARK Survival Ascended/ShooterGame/ArkAscended.exe");
        assert_eq!(launchers.find(&ark).unwrap().name, "ARK: Survival Ascended");
        assert!(
            launchers
                .find(&root.join("steamapps/common/rocketleaguex/a.exe"))
                .is_none()
        );
    }

    #[test]
    fn missing_steam_folder_finds_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let mut launchers = Launchers::default();
        launchers.scan_steam(&temp.path().join("nope"));
        launchers.scan_epic(&temp.path().join("nope"));
        assert!(launchers.is_empty());
    }

    #[test]
    fn finds_epic_games() {
        let temp = tempfile::tempdir().unwrap();
        let games = temp.path().join("Epic Games");
        let item = |name: &str, dir: &str, incomplete: bool| {
            serde_json::json!({
                "DisplayName": name,
                "InstallLocation": games.join(dir),
                "bIsIncompleteInstall": incomplete,
            })
            .to_string()
        };
        write(
            &temp.path().join("m/a.item"),
            &item("Fortnite", "Fortnite", false),
        );
        write(&temp.path().join("m/b.item"), &item("Half", "Half", true));
        write(&temp.path().join("m/c.item"), "{ not json");
        write(&temp.path().join("m/d.txt"), &item("Other", "Other", false));

        let mut launchers = Launchers::default();
        launchers.scan_epic(&temp.path().join("m"));
        assert_eq!(launchers.len(), 1);
        let exe =
            games.join("Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe");
        let found = launchers.find(&exe).unwrap();
        assert_eq!(found.name, "Fortnite");
        assert_eq!(found.source, GameSource::Epic);
    }

    #[test]
    fn nested_install_picks_the_deepest_folder() {
        let mut launchers = Launchers::default();
        for (name, dir) in [("Outer", "C:\\Games"), ("Inner", "C:\\Games\\Inner")] {
            launchers.add(InstalledGame {
                name: name.to_owned(),
                dir: PathBuf::from(dir),
                source: GameSource::Steam,
            });
        }
        let find = |exe: &str| launchers.find(Path::new(exe)).map(|g| g.name.as_str());
        assert_eq!(find("c:/games/inner/game.exe"), Some("Inner"));
        assert_eq!(find("C:\\Games\\Other\\game.exe"), Some("Outer"));
        assert_eq!(find("C:\\Gamesx\\game.exe"), None);
    }
}
