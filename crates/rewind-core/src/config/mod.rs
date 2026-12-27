mod edit;
mod file;
mod programs;

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::games::GameRules;
use crate::hotkey::Hotkey;
use crate::monitor::MonitorChoice;
use crate::paths;

pub use file::{change, create_if_missing, load, load_or_default};

pub const BUFFER_SECONDS: RangeInclusive<u32> = 10..=600;
pub const FIXED_FPS: RangeInclusive<u32> = 10..=500;
pub const SHRINK_FPS: RangeInclusive<u32> = 10..=240;
pub const DEFAULT_SHRINK_FPS: u32 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<Hotkey>,
    pub buffer_seconds: u32,
    pub fps: Fps,
    pub output_dir: PathBuf,
    pub monitor: MonitorChoice,
    pub microphone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone_device: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignored_apps: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub games: BTreeMap<String, String>,
    pub autostart: bool,
    pub run_as_admin: bool,
    pub check_for_updates: bool,
    pub shrink_clips: bool,
    pub shrink_fps: ShrinkFps,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: None,
            buffer_seconds: 45,
            fps: Fps::Monitor,
            output_dir: paths::default_output_dir(),
            monitor: MonitorChoice::Automatic,
            microphone: true,
            microphone_device: None,
            ignored_apps: Vec::new(),
            games: BTreeMap::new(),
            autostart: true,
            run_as_admin: false,
            check_for_updates: true,
            shrink_clips: true,
            shrink_fps: ShrinkFps::Fixed(DEFAULT_SHRINK_FPS),
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |field, reason: String| Err(ConfigError::Invalid { field, reason });

        if !BUFFER_SECONDS.contains(&self.buffer_seconds) {
            return invalid("buffer-seconds", range_reason(&BUFFER_SECONDS));
        }
        if let Fps::Fixed(fps) = self.fps
            && !FIXED_FPS.contains(&fps)
        {
            return invalid("fps", fps_reason());
        }
        if let ShrinkFps::Fixed(fps) = self.shrink_fps
            && !SHRINK_FPS.contains(&fps)
        {
            return invalid("shrink-fps", shrink_fps_reason());
        }
        if self.output_dir.to_str().is_none() {
            return invalid("output-dir", "must only contain valid Unicode".to_owned());
        }
        if !self.output_dir.is_absolute() {
            return invalid(
                "output-dir",
                "must be a full path, like D:\\Clips".to_owned(),
            );
        }
        if self.monitor == MonitorChoice::Fixed(String::new()) {
            return invalid(
                "monitor",
                "must be \"automatic\" or the name of a monitor".to_owned(),
            );
        }
        if self
            .microphone_device
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
        {
            return invalid(
                "microphone-device",
                "must be a device id, or left out for the Windows default".to_owned(),
            );
        }
        if self.ignored_apps.iter().any(|exe| exe.trim().is_empty()) {
            return invalid("ignored-apps", "must not contain empty names".to_owned());
        }
        let mut programs: Vec<String> =
            self.games.keys().map(|e| e.trim().to_lowercase()).collect();
        programs.sort();
        programs.dedup();
        if programs.len() != self.games.len() {
            return invalid("games", "lists the same program twice".to_owned());
        }
        if self
            .games
            .iter()
            .any(|(exe, name)| exe.trim().is_empty() || name.trim().is_empty())
        {
            return invalid(
                "games",
                "needs a program and a name, like \"Game.exe\" = \"My Game\"".to_owned(),
            );
        }
        Ok(())
    }

    pub fn game_rules(&self) -> GameRules {
        GameRules::new(&self.games, &self.ignored_apps)
    }
}

fn range_reason(range: &RangeInclusive<u32>) -> String {
    format!("must be between {} and {}", range.start(), range.end())
}

fn fps_reason() -> String {
    keyword_or_range(MONITOR, &FIXED_FPS)
}

fn shrink_fps_reason() -> String {
    keyword_or_range(ORIGINAL, &SHRINK_FPS)
}

fn keyword_or_range(keyword: &str, range: &RangeInclusive<u32>) -> String {
    format!(
        "must be \"{keyword}\" or {}",
        range_reason(range).trim_start_matches("must be ")
    )
}

const MONITOR: &str = "monitor";
const ORIGINAL: &str = "original";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FpsValue", into = "FpsValue")]
pub enum Fps {
    Monitor,
    Fixed(u32),
}

/// The frame rate of shrunk clips: the original one, or at most this many frames per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FpsValue", into = "FpsValue")]
pub enum ShrinkFps {
    Original,
    Fixed(u32),
}

impl ShrinkFps {
    pub fn limit(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Fixed(fps) => Some(fps),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum FpsValue {
    Text(String),
    Number(i64),
    Float(f64),
}

impl FpsValue {
    /// `None` for the keyword, the number otherwise.
    fn parse(self, keyword: &str, reason: fn() -> String) -> Result<Option<u32>, String> {
        match self {
            Self::Text(s) if s.trim().eq_ignore_ascii_case(keyword) => Ok(None),
            Self::Number(n) => u32::try_from(n).map(Some).map_err(|_| reason()),
            Self::Text(_) | Self::Float(_) => Err(reason()),
        }
    }

    fn new(keyword: &str, fps: Option<u32>) -> Self {
        fps.map_or_else(
            || Self::Text(keyword.to_owned()),
            |n| Self::Number(n.into()),
        )
    }
}

impl TryFrom<FpsValue> for Fps {
    type Error = String;

    fn try_from(value: FpsValue) -> Result<Self, Self::Error> {
        Ok(value
            .parse(MONITOR, fps_reason)?
            .map_or(Fps::Monitor, Fps::Fixed))
    }
}

impl From<Fps> for FpsValue {
    fn from(fps: Fps) -> Self {
        FpsValue::new(
            MONITOR,
            match fps {
                Fps::Monitor => None,
                Fps::Fixed(n) => Some(n),
            },
        )
    }
}

impl TryFrom<FpsValue> for ShrinkFps {
    type Error = String;

    fn try_from(value: FpsValue) -> Result<Self, Self::Error> {
        Ok(value
            .parse(ORIGINAL, shrink_fps_reason)?
            .map_or(ShrinkFps::Original, ShrinkFps::Fixed))
    }
}

impl From<ShrinkFps> for FpsValue {
    fn from(fps: ShrinkFps) -> Self {
        FpsValue::new(ORIGINAL, fps.limit())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read or write {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("`{field}` {reason}")]
    Invalid { field: &'static str, reason: String },
}

impl ConfigError {
    /// The error without the file path, short enough for a banner.
    pub fn summary(&self) -> String {
        match self {
            Self::Io { source, .. } => source.to_string(),
            Self::Parse { message, .. } => message.clone(),
            Self::Invalid { .. } => self.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(change: impl FnOnce(&mut Config)) -> Config {
        let mut config = Config::default();
        change(&mut config);
        config
    }

    #[test]
    fn default_is_valid_and_has_no_hotkey() {
        let config = Config::default();
        assert!(config.validate().is_ok());
        assert_eq!(config.hotkey, None);
        assert_eq!(config.buffer_seconds, 45);
        assert_eq!(config.fps, Fps::Monitor);
        assert!(config.output_dir.is_absolute());
        assert!(config.microphone);
        assert_eq!(config.microphone_device, None);
    }

    #[test]
    fn a_chosen_microphone_needs_an_id() {
        for (id, ok) in [("", false), (" ", false), ("{0.0.1.00000000}.{abc}", true)] {
            let config = with(|c| c.microphone_device = Some(id.to_owned()));
            assert_eq!(config.validate().is_ok(), ok, "{id:?}");
        }
    }

    #[test]
    fn buffer_seconds_bounds() {
        for (seconds, ok) in [
            (0, false),
            (9, false),
            (10, true),
            (600, true),
            (601, false),
        ] {
            let config = with(|c| c.buffer_seconds = seconds);
            assert_eq!(config.validate().is_ok(), ok, "{seconds}");
        }
    }

    #[test]
    fn fixed_fps_bounds() {
        for (fps, ok) in [(9, false), (10, true), (500, true), (501, false)] {
            let config = with(|c| c.fps = Fps::Fixed(fps));
            assert_eq!(config.validate().is_ok(), ok, "{fps}");
        }
    }

    #[test]
    fn output_dir_must_be_a_full_path() {
        for (dir, ok) in [
            ("", false),
            ("clips", false),
            ("C:clips", false),
            ("\\clips", false),
            ("D:\\Clips", true),
            ("\\\\server\\share\\clips", true),
        ] {
            let config = with(|c| c.output_dir = PathBuf::from(dir));
            assert_eq!(config.validate().is_ok(), ok, "{dir}");
        }
    }

    #[test]
    fn a_fixed_monitor_needs_a_name() {
        assert!(
            with(|c| c.monitor = MonitorChoice::Fixed(String::new()))
                .validate()
                .is_err()
        );
        let monitor = MonitorChoice::Fixed("DELL S2721DGF".to_owned());
        assert!(with(|c| c.monitor = monitor).validate().is_ok());
    }

    #[test]
    fn game_lists_need_names() {
        assert!(
            with(|c| c.ignored_apps = vec!["chrome.exe".to_owned()])
                .validate()
                .is_ok()
        );
        assert!(
            with(|c| c.ignored_apps = vec![" ".to_owned()])
                .validate()
                .is_err()
        );
        for (exe, name, ok) in [
            ("Game.exe", "My Game", true),
            ("", "x", false),
            ("a.exe", " ", false),
        ] {
            let config = with(|c| {
                c.games.insert(exe.to_owned(), name.to_owned());
            });
            assert_eq!(config.validate().is_ok(), ok, "{exe:?} = {name:?}");
        }
        let twice = with(|c| {
            c.games.insert("Game.exe".to_owned(), "A".to_owned());
            c.games.insert("GAME.EXE ".to_owned(), "B".to_owned());
        });
        assert!(twice.validate().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn output_dir_must_be_unicode() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let mut wide: Vec<u16> = "D:\\clips".encode_utf16().collect();
        wide.push(0xD800);
        let config = with(|c| c.output_dir = OsString::from_wide(&wide).into());
        assert!(matches!(
            config.validate(),
            Err(ConfigError::Invalid {
                field: "output-dir",
                ..
            })
        ));
    }
}
