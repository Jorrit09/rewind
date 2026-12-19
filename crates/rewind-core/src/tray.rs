use crate::status::RecorderStatus;

const APP: &str = "Rewind";
const PAUSE: &str = "Pause recording";
const RESUME: &str = "Resume recording";
pub const OPEN_FOLDER: &str = "Open clips folder";
pub const OPEN_SETTINGS: &str = "Settings";
pub const QUIT: &str = "Quit Rewind";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    TogglePause,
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

#[cfg(test)]
mod tests {
    use super::*;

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
