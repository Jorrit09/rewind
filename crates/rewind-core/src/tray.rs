use crate::status::RecorderStatus;

const APP: &str = "Rewind";
const PAUSE: &str = "Pause recording";
const RESUME: &str = "Resume recording";
pub const OPEN_APP: &str = "Open Rewind";
pub const OPEN_FOLDER: &str = "Open clips folder";
pub const OPEN_SETTINGS: &str = "Settings";
pub const QUIT: &str = "Quit Rewind";
const VERSION: &str = "Version";
const UPDATE: &str = "Update";
const INSTALLS_NEXT_START: &str = "installs on next start";
const SHRINKING: &str = "Shrinking";
const OF: &str = "of";
const CLIP_WAITING: &str = "clip waiting to shrink";
const CLIPS_WAITING: &str = "clips waiting to shrink";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenApp,
    SetPaused(bool),
    OpenFolder,
    OpenSettings,
    Quit,
}

pub fn tooltip(status: RecorderStatus) -> String {
    let summary = match status {
        RecorderStatus::Error => "Not recording",
        other => other.summary(),
    };
    format!("{APP} · {summary}")
}

pub fn pause_label(status: RecorderStatus) -> &'static str {
    match status {
        RecorderStatus::Paused => RESUME,
        RecorderStatus::Recording | RecorderStatus::Error => PAUSE,
    }
}

pub fn version_label(current: &str, ready: Option<&str>) -> String {
    match ready {
        Some(next) => format!("{UPDATE} {next} {INSTALLS_NEXT_START}"),
        None => format!("{VERSION} {current}"),
    }
}

/// The shrink line of the tray menu: progress while shrinking, otherwise what is waiting.
pub fn shrink_label(running: bool, done: usize, waiting: usize) -> Option<String> {
    if running {
        let total = done + waiting.max(1);
        return Some(format!("{SHRINKING} {} {OF} {total}", done + 1));
    }
    match waiting {
        0 => None,
        1 => Some(format!("1 {CLIP_WAITING}")),
        n => Some(format!("{n} {CLIPS_WAITING}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shrink_line_shows_progress_or_what_waits() {
        assert_eq!(shrink_label(false, 0, 0), None);
        assert_eq!(
            shrink_label(false, 2, 1).as_deref(),
            Some("1 clip waiting to shrink")
        );
        assert_eq!(
            shrink_label(false, 0, 3).as_deref(),
            Some("3 clips waiting to shrink")
        );
        assert_eq!(
            shrink_label(true, 1, 4).as_deref(),
            Some("Shrinking 2 of 5")
        );
        assert_eq!(
            shrink_label(true, 0, 0).as_deref(),
            Some("Shrinking 1 of 1")
        );
    }

    #[test]
    fn the_version_line_announces_a_ready_update() {
        assert_eq!(version_label("0.3.0", None), "Version 0.3.0");
        assert_eq!(
            version_label("0.3.0", Some("0.3.1")),
            "Update 0.3.1 installs on next start"
        );
    }

    #[test]
    fn the_pause_item_offers_the_opposite_of_now() {
        assert_eq!(pause_label(RecorderStatus::Recording), "Pause recording");
        assert_eq!(pause_label(RecorderStatus::Error), "Pause recording");
        assert_eq!(pause_label(RecorderStatus::Paused), "Resume recording");
    }

    #[test]
    fn tooltips_stay_short() {
        assert_eq!(tooltip(RecorderStatus::Recording), "Rewind · Recording");
        assert_eq!(tooltip(RecorderStatus::Paused), "Rewind · Paused");
        assert_eq!(tooltip(RecorderStatus::Error), "Rewind · Not recording");
        for status in [
            RecorderStatus::Recording,
            RecorderStatus::Paused,
            RecorderStatus::Error,
        ] {
            assert!(tooltip(status).encode_utf16().count() < 128);
        }
    }
}
