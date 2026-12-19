use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathKey(String);

impl PathKey {
    pub fn new(path: &Path) -> Self {
        let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
        Self(text.trim_end_matches('\\').to_owned())
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('\\').next().unwrap_or(&self.0)
    }

    pub(super) fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('\\').filter(|part| !part.is_empty())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub fn is_inside(path: &PathKey, dir: &PathKey) -> bool {
    path.0
        .strip_prefix(&dir.0)
        .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_paths_like_windows() {
        let key = |s: &str| PathKey::new(Path::new(s));
        assert_eq!(key("C:/Games/Steam/"), key("c:\\games\\steam"));
        assert_eq!(key("C:\\Games\\Game.EXE").file_name(), "game.exe");
        assert_eq!(key("Game.exe").file_name(), "game.exe");
        assert!(is_inside(&key("C:\\Games\\a\\b.exe"), &key("c:/games")));
        assert!(!is_inside(&key("C:\\Gamesx\\b.exe"), &key("c:/games")));
        assert!(!is_inside(&key("C:\\Games"), &key("c:/games")));
    }
}
