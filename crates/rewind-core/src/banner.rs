use std::path::Path;
use std::time::Duration;

const SAVED: &str = "Clip saved";
const NOT_SAVED: &str = "Clip not saved";
const DISK_FULL: &str = "Disk is full. Free up space and try again.";
const CLIPS_DISK_FULL: &str = "The disk with your clips is full";
const CLIPS_FOLDER_FAILED: &str = "Your clips folder can't be used";
const SAVED_IN: &str = "Clip saved in";
const FAILED: &str = "Something went wrong. The log has the details.";
const NOTHING_YET: &str = "Nothing recorded yet";
const STARTING: &str = "Rewind is still starting the recording.";
const PAUSED: &str = "Recording is paused";
const RESUME_FIRST: &str = "Resume it from the tray icon to save clips.";
const HOTKEY_TAKEN: &str = "is in use by another app";
const CHOOSE_ANOTHER: &str = "Choose another one in Settings from the tray icon.";
const SETTINGS_ERROR: &str = "Settings have an error";
const SETTINGS_APPLIED: &str = "Settings applied";
const RESTARTED: &str = "Recording started again with the new settings.";
const RUNS_AS_ADMIN: &str = "runs as administrator";
const TURN_ON_ADMIN: &str = "Turn on Run as administrator in Settings.";
const SIGN_IN_AGAIN: &str = "Rewind gets admin rights the next time you sign in to Windows.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Saved,
    Failed,
    /// Something the user has to fix, shown longer than the other banners.
    Setup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerMessage {
    pub kind: BannerKind,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveFailure {
    DiskFull,
    Other,
}

impl BannerMessage {
    pub fn saved(game: Option<&str>, length: Duration) -> Self {
        let length = length_text(length);
        let (title, detail) = match game {
            Some(game) => (game.to_owned(), format!("{SAVED} · {length}")),
            None => (SAVED.to_owned(), length),
        };
        Self {
            kind: BannerKind::Saved,
            title,
            detail,
        }
    }

    pub fn failed(failure: SaveFailure) -> Self {
        let detail = match failure {
            SaveFailure::DiskFull => DISK_FULL,
            SaveFailure::Other => FAILED,
        };
        Self::failure(NOT_SAVED, detail)
    }

    /// The clip is in `folder` because of what went wrong in the clips folder.
    pub fn saved_elsewhere(failure: SaveFailure, folder: &Path) -> Self {
        let why = match failure {
            SaveFailure::DiskFull => CLIPS_DISK_FULL,
            SaveFailure::Other => CLIPS_FOLDER_FAILED,
        };
        let parts: Vec<_> = folder.iter().map(|part| part.to_string_lossy()).collect();
        let place = parts[parts.len().saturating_sub(2)..].join("\\");
        Self::setup(why, &format!("{SAVED_IN} {place}"))
    }

    pub fn nothing_recorded() -> Self {
        Self::failure(NOTHING_YET, STARTING)
    }

    pub fn paused() -> Self {
        Self::failure(PAUSED, RESUME_FIRST)
    }

    pub fn hotkey_taken(hotkey: &str) -> Self {
        Self::setup(&format!("{hotkey} {HOTKEY_TAKEN}"), CHOOSE_ANOTHER)
    }

    pub fn game_runs_as_admin(game: &str, run_as_admin_on: bool) -> Self {
        let detail = if run_as_admin_on {
            SIGN_IN_AGAIN
        } else {
            TURN_ON_ADMIN
        };
        Self::setup(&format!("{game} {RUNS_AS_ADMIN}"), detail)
    }

    pub fn settings_error(summary: &str) -> Self {
        Self::setup(SETTINGS_ERROR, summary)
    }

    pub fn settings_applied() -> Self {
        Self {
            kind: BannerKind::Saved,
            title: SETTINGS_APPLIED.to_owned(),
            detail: RESTARTED.to_owned(),
        }
    }

    fn setup(title: &str, detail: &str) -> Self {
        Self {
            kind: BannerKind::Setup,
            title: title.to_owned(),
            detail: detail.to_owned(),
        }
    }

    fn failure(title: &str, detail: &str) -> Self {
        Self {
            kind: BannerKind::Failed,
            title: title.to_owned(),
            detail: detail.to_owned(),
        }
    }
}

pub(crate) fn length_text(length: Duration) -> String {
    let seconds = length.as_secs_f64().round() as u64;
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_naturally() {
        assert_eq!(length_text(Duration::from_millis(44_600)), "45 s");
        assert_eq!(length_text(Duration::from_millis(200)), "0 s");
        assert_eq!(length_text(Duration::from_secs(120)), "2 min");
        assert_eq!(length_text(Duration::from_secs(90)), "1 min 30 s");
        assert_eq!(length_text(Duration::from_millis(59_600)), "1 min");
    }

    #[test]
    fn a_saved_clip_leads_with_the_game() {
        let message = BannerMessage::saved(Some("Rocket League"), Duration::from_secs(45));
        assert_eq!(message.kind, BannerKind::Saved);
        assert_eq!(message.title, "Rocket League");
        assert_eq!(message.detail, "Clip saved · 45 s");

        let desktop = BannerMessage::saved(None, Duration::from_secs(30));
        assert_eq!(desktop.title, "Clip saved");
        assert_eq!(desktop.detail, "30 s");
    }

    #[test]
    fn failures_say_what_to_do() {
        let full = BannerMessage::failed(SaveFailure::DiskFull);
        assert_eq!(full.kind, BannerKind::Failed);
        assert_eq!(full.title, "Clip not saved");
        assert!(full.detail.starts_with("Disk is full"));
        let folder = Path::new("C:\\Users\\Me\\Videos\\Rescued");
        let elsewhere = BannerMessage::saved_elsewhere(SaveFailure::DiskFull, folder);
        assert_eq!(elsewhere.kind, BannerKind::Setup);
        assert_eq!(elsewhere.detail, "Clip saved in Videos\\Rescued");
        assert_eq!(BannerMessage::nothing_recorded().kind, BannerKind::Failed);
        assert_eq!(BannerMessage::paused().title, "Recording is paused");
    }
}
