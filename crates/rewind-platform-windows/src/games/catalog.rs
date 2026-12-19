use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rewind_core::games::{InstalledPrograms, Launchers, PathKey};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::core::{PCWSTR, w};

use crate::registry::{open, read_string, subkeys};

const RELOAD_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Catalog {
    pub launchers: Launchers,
    pub programs: InstalledPrograms,
    windows_games: Vec<PathKey>,
    loaded: Option<Instant>,
}

impl Catalog {
    pub fn load(&mut self) {
        let mut launchers = Launchers::default();
        if let Some(steam) = steam_root() {
            launchers.scan_steam(&steam);
        }
        if let Some(data) = std::env::var_os("ProgramData") {
            launchers.scan_epic(&Path::new(&data).join("Epic\\EpicGamesLauncher\\Data\\Manifests"));
        }
        self.launchers = launchers;
        self.programs = installed_programs();
        self.windows_games = windows_games().iter().map(|p| PathKey::new(p)).collect();
        self.loaded = Some(Instant::now());
        tracing::debug!(
            launcher_games = self.launchers.len(),
            installed_programs = self.programs.len(),
            windows_games = self.windows_games.len(),
            "game list loaded"
        );
    }

    pub fn ensure_loaded(&mut self) {
        if self.loaded.is_none() {
            self.load();
        }
    }

    pub fn reload_if_stale(&mut self) -> bool {
        if self.loaded.is_some_and(|at| at.elapsed() < RELOAD_AFTER) {
            return false;
        }
        self.load();
        true
    }

    pub fn windows_knows(&self, exe: &Path) -> bool {
        let exe = PathKey::new(exe);
        let name_only = exe.file_name().len() == exe.len();
        self.windows_games
            .iter()
            .any(|known| *known == exe || (name_only && known.file_name() == exe.file_name()))
    }
}

fn steam_root() -> Option<PathBuf> {
    let path = read_string(
        HKEY_CURRENT_USER,
        w!("Software\\Valve\\Steam"),
        w!("SteamPath"),
    )?;
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn windows_games() -> Vec<PathBuf> {
    let Some(children) = open(HKEY_CURRENT_USER, w!("System\\GameConfigStore\\Children")) else {
        return Vec::new();
    };
    subkeys(&children)
        .iter()
        .filter_map(|child| {
            read_string(children.0, PCWSTR(child.as_ptr()), w!("MatchedExeFullPath"))
        })
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn installed_programs() -> InstalledPrograms {
    const UNINSTALL: [(HKEY, PCWSTR); 3] = [
        (
            HKEY_LOCAL_MACHINE,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            w!("Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
        (
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
    ];
    let mut programs = InstalledPrograms::default();
    for (root, path) in UNINSTALL {
        let Some(list) = open(root, path) else {
            continue;
        };
        for entry in subkeys(&list) {
            let entry = PCWSTR(entry.as_ptr());
            if let (Some(dir), Some(name)) = (
                read_string(list.0, entry, w!("InstallLocation")),
                read_string(list.0, entry, w!("DisplayName")),
            ) {
                programs.add(Path::new(dir.trim().trim_matches('"')), &name);
            }
        }
    }
    programs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_without_failing() {
        let mut catalog = Catalog::default();
        catalog.ensure_loaded();
        assert!(!catalog.reload_if_stale());
        assert!(!catalog.windows_knows(Path::new("C:\\Windows\\explorer.exe")));
    }

    #[test]
    fn matches_windows_games_by_path_or_by_name() {
        let catalog = Catalog {
            windows_games: vec![PathKey::new(Path::new("C:\\Games\\GTA5.exe"))],
            ..Default::default()
        };
        assert!(catalog.windows_knows(Path::new("c:/games/gta5.EXE")));
        assert!(catalog.windows_knows(Path::new("GTA5.exe")));
        assert!(!catalog.windows_knows(Path::new("D:\\Other\\GTA5.exe")));
    }
}
