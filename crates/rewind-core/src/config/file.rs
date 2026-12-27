use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::edit::edited;
use super::{Config, ConfigError};

const TEMPLATE: &str = include_str!("template.toml");

/// Loads the config, falling back to the defaults when the file cannot be used.
pub fn load_or_default(path: &Path) -> (Config, Option<ConfigError>) {
    match load(path) {
        Ok(config) => (config, None),
        Err(error) => (Config::default(), Some(error)),
    }
}

/// Writes a config with every setting explained, so there is a file to open and edit.
pub fn create_if_missing(path: &Path) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    match File::create_new(path) {
        Ok(mut file) => file.write_all(TEMPLATE.as_bytes()).map_err(io_err),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(io_err(e)),
    }
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let parse_err = |message: String| ConfigError::Parse {
        path: path.to_owned(),
        message,
    };

    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            return Err(parse_err("the file must be saved as UTF-8".to_owned()));
        }
        Err(source) => {
            return Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };
    let text = without_mark(&text);

    let config: Config = toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .map(|span| text[..span.start].matches('\n').count() + 1);
        parse_err(match line {
            Some(line) => format!("line {line}: {}", e.message()),
            None => e.message().to_owned(),
        })
    })?;
    config.validate()?;
    Ok(config)
}

/// Held while the file is read, changed and written back.
static CHANGING: Mutex<()> = Mutex::new(());

/// Changes settings in the file and returns the new config. The notes in the file stay.
pub fn change(path: &Path, apply: impl FnOnce(&mut Config)) -> Result<Config, ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    create_if_missing(path)?;
    let before = load(path)?;
    let mut after = before.clone();
    apply(&mut after);
    after.validate()?;
    if after == before {
        return Ok(after);
    }
    let text = fs::read_to_string(path).map_err(io_err)?;
    let text =
        edited(without_mark(&text), &before, &after).map_err(|message| ConfigError::Parse {
            path: path.to_owned(),
            message,
        })?;
    replace(path, &text).map_err(io_err)?;
    Ok(after)
}

fn without_mark(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = temp_path(path);
    let result = write_synced(&tmp, text.as_bytes()).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Fps, ShrinkFps};
    use crate::hotkey::Hotkey;
    use crate::monitor::MonitorChoice;

    fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let path = dir.path().join("config.toml");
        fs::write(&path, text).unwrap();
        path
    }

    fn parse_message(dir: &tempfile::TempDir, text: &str) -> String {
        match load(&write(dir, text)) {
            Err(ConfigError::Parse { message, .. }) => message,
            other => panic!("expected a parse error for {text:?}, got {other:?}"),
        }
    }

    #[test]
    fn the_template_only_explains_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&write(&dir, TEMPLATE)).unwrap(), Config::default());
    }

    #[test]
    fn every_example_in_the_template_is_valid() {
        let dir = tempfile::tempdir().unwrap();
        let examples: String = TEMPLATE
            .lines()
            .filter_map(|line| line.strip_prefix("# "))
            .filter(|line| line.contains(" = ") || line.starts_with('[') && !line.contains(' '))
            .map(|line| format!("{line}\n"))
            .collect();
        let config = load(&write(&dir, &examples)).unwrap();
        assert_eq!(config.hotkey, "Alt+F10".parse().ok());
        assert_eq!(config.output_dir, PathBuf::from("D:\\Clips"));
        assert_eq!(config.games.len(), 1);
        assert_eq!(config.ignored_apps.len(), 2);
    }

    #[test]
    fn create_if_missing_writes_the_template_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Rewind").join("config.toml");
        create_if_missing(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), TEMPLATE);
        fs::write(&path, "hotkey = \"F9\"").unwrap();
        create_if_missing(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hotkey = \"F9\"");
    }

    #[test]
    fn a_broken_file_falls_back_to_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let (config, error) = load_or_default(&write(&dir, "hotkey = \"Nope+Q\"\nfps = 5"));
        assert_eq!(config, Config::default());
        let summary = error.unwrap().summary();
        assert!(summary.starts_with("line 1:"), "{summary}");
        assert!(!summary.contains("config.toml"), "{summary}");

        let (config, error) = load_or_default(&write(&dir, "fps = 5"));
        assert_eq!(config, Config::default());
        assert!(error.unwrap().summary().starts_with("`fps`"));
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&dir.path().join("nope.toml")).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn empty_and_whitespace_files_give_defaults() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["", "   \n\n", "\u{feff}", "\r\n"] {
            assert_eq!(load(&write(&dir, text)).unwrap(), Config::default());
        }
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = load(&write(&dir, "\u{feff}buffer-seconds = 90\r\n")).unwrap();
        assert_eq!(config.buffer_seconds, 90);
        assert_eq!(config.fps, Fps::Monitor);
        assert_eq!(config.hotkey, None);
    }

    #[test]
    fn reads_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let text =
            "hotkey = \"alt+f10\"\nbuffer-seconds = 30\nfps = 144\noutput-dir = 'D:\\Clips'\n";
        let config = load(&write(&dir, text)).unwrap();
        assert_eq!(config.hotkey, Some("Alt+F10".parse::<Hotkey>().unwrap()));
        assert_eq!(config.buffer_seconds, 30);
        assert_eq!(config.fps, Fps::Fixed(144));
        assert_eq!(config.output_dir, PathBuf::from("D:\\Clips"));
        assert!(config.microphone);

        let muted = load(&write(&dir, "microphone = false\n")).unwrap();
        assert!(!muted.microphone);
    }

    #[test]
    fn shrink_fps_takes_original_or_a_number() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&write(&dir, "shrink-fps = \"Original\""))
                .unwrap()
                .shrink_fps,
            ShrinkFps::Original
        );
        assert_eq!(
            load(&write(&dir, "shrink-fps = 30")).unwrap().shrink_fps,
            ShrinkFps::Fixed(30)
        );
        assert_eq!(
            load(&write(&dir, "")).unwrap().shrink_fps,
            ShrinkFps::Fixed(60)
        );
        for bad in [
            "shrink-fps = 300",
            "shrink-fps = 5",
            "shrink-fps = \"monitor\"",
            "shrink-fps = 59.9",
        ] {
            let (config, error) = load_or_default(&write(&dir, bad));
            assert_eq!(config, Config::default(), "{bad}");
            assert!(error.unwrap().summary().contains("original"), "{bad}");
        }
    }

    #[test]
    fn fps_monitor_is_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&write(&dir, "fps = \" Monitor \"")).unwrap().fps,
            Fps::Monitor
        );
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&write(&dir, "from-a-newer-version = true\n")).is_ok());
    }

    #[test]
    fn broken_files_are_errors_not_defaults() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "buffer-seconds = ",
            "buffer-seconds = \"lots\"",
            "buffer-seconds = -5",
            "fps = \"fast\"",
            "fps = -5",
            "fps = 60.5",
            "hotkey = \"Ctrl+Banana\"",
            "hotkey = \"S\"",
        ] {
            parse_message(&dir, text);
        }
    }

    #[test]
    fn parse_errors_name_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let message = parse_message(&dir, "buffer-seconds = 45\n\nfps = \"fast\"\n");
        assert!(message.starts_with("line 3:"), "{message}");
        assert!(message.contains("monitor"), "{message}");
        assert!(!message.contains("FpsValue"), "{message}");
    }

    #[test]
    fn out_of_range_values_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "buffer-seconds = 5",
            "fps = 1000",
            "output-dir = ''",
            "output-dir = 'clips'",
        ] {
            assert!(
                matches!(load(&write(&dir, text)), Err(ConfigError::Invalid { .. })),
                "{text}"
            );
        }
    }

    #[test]
    fn utf16_file_asks_for_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, [0xff, 0xfe, b'f', 0x00]).unwrap();
        assert!(
            matches!(load(&path), Err(ConfigError::Parse { message, .. }) if message.contains("UTF-8"))
        );
    }

    fn everything_changed() -> Config {
        Config {
            hotkey: Some("Ctrl+Shift+F9".parse().unwrap()),
            buffer_seconds: 60,
            fps: Fps::Fixed(120),
            output_dir: PathBuf::from("E:\\Rewind clips"),
            monitor: MonitorChoice::Fixed("DELL S2721DGF".to_owned()),
            microphone: false,
            microphone_device: Some("{0.0.1.00000000}.{abc}".to_owned()),
            ignored_apps: vec!["chrome.exe".to_owned()],
            games: [("HLL.exe".to_owned(), "Hell Let Loose".to_owned())].into(),
            autostart: false,
            run_as_admin: true,
            check_for_updates: false,
            shrink_clips: false,
            shrink_fps: ShrinkFps::Original,
        }
    }

    #[test]
    fn every_setting_can_change_and_change_back() {
        let dir = tempfile::tempdir().unwrap();
        for start in ["", TEMPLATE, &TEMPLATE.replace('\n', "\r\n")] {
            let path = write(&dir, start);
            let all = everything_changed();
            assert_eq!(change(&path, |c| *c = all.clone()).unwrap(), all);
            assert_eq!(load(&path).unwrap(), all);
            change(&path, |c| *c = Config::default()).unwrap();
            assert_eq!(load(&path).unwrap(), Config::default());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_change_uses_the_example_in_the_notes() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir, TEMPLATE);
        change(&path, |c| c.buffer_seconds = 90).unwrap();
        let expected = TEMPLATE.replace("# buffer-seconds = 45", "buffer-seconds = 90");
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }

    #[test]
    fn a_change_keeps_notes_and_unknown_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            &dir,
            "# mine\nfps = 60 # smooth\nnewer = 1\n# the headset\nmicrophone-device = \"a\"\n\n[games]\n\"a.exe\" = \"A\"\n",
        );
        change(&path, |c| {
            c.fps = Fps::Fixed(144);
            c.microphone_device = None;
            c.autostart = false;
        })
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        for kept in [
            "# mine\nfps = 144 # smooth\nnewer = 1\n",
            "# the headset\n# microphone-device = \"a\"\n",
            "\"a.exe\" = \"A\"",
        ] {
            assert!(text.contains(kept), "{kept:?} in {text:?}");
        }
        assert!(!load(&path).unwrap().autostart);
    }

    #[test]
    fn a_change_makes_the_file_and_leaves_the_same_settings_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Rewind").join("config.toml");
        change(&path, |c| c.microphone = false).unwrap();
        assert!(!load(&path).unwrap().microphone);

        let path = write(&dir, "\u{feff}fps = \"Monitor\"\r\n");
        change(&path, |c| c.fps = Fps::Monitor).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("\"Monitor\""));
    }

    #[test]
    fn a_change_never_writes_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir, "fps = 60\n");
        assert!(change(&path, |c| c.buffer_seconds = 1).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "fps = 60\n");

        let path = write(&dir, "fps = 5\n");
        assert!(change(&path, |c| c.buffer_seconds = 60).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "fps = 5\n");
    }

    #[test]
    fn a_failed_write_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::create_dir(&path).unwrap();
        assert!(replace(&path, "").is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn changes_from_two_threads_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let path = &path;
                scope.spawn(move || {
                    for number in 0..5 {
                        change(path, |config| {
                            config.add_game(&format!("{thread}-{number}.exe"), "Game");
                        })
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(load(&path).unwrap().games.len(), 20);
    }
}
