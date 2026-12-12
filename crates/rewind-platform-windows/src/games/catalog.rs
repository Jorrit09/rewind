use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rewind_core::games::{Launchers, PathKey};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::win::wide_to_string;

const RELOAD_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Catalog {
    pub launchers: Launchers,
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
        self.windows_games = windows_games().iter().map(|p| PathKey::new(p)).collect();
        self.loaded = Some(Instant::now());
        tracing::debug!(
            launcher_games = self.launchers.len(),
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

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open(parent: HKEY, path: PCWSTR) -> Option<Key> {
    let mut key = HKEY::default();
    let status = unsafe { RegOpenKeyExW(parent, path, None, KEY_READ, &mut key) };
    (status == ERROR_SUCCESS).then_some(Key(key))
}

fn read_string(key: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut bytes = 0u32;
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || bytes < 2 {
        return None;
    }
    let mut buffer = vec![0u16; usize::try_from(bytes).ok()?.div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    Some(wide_to_string(&buffer))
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
    let mut games = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut len = u32::try_from(name.len()).unwrap_or(0);
        let status = unsafe {
            RegEnumKeyExW(
                children.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let child = HSTRING::from_wide(&name[..usize::try_from(len).unwrap_or(0)]);
        if let Some(path) =
            read_string(children.0, PCWSTR(child.as_ptr()), w!("MatchedExeFullPath"))
            && !path.is_empty()
        {
            games.push(PathBuf::from(path));
        }
    }
    games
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
