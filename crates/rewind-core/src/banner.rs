use std::time::Duration;

const SAVED: &str = "Clip saved";
const NOT_SAVED: &str = "Clip not saved";
const DISK_FULL: &str = "Disk is full. Free up space and try again.";
const FAILED: &str = "Something went wrong. The log has the details.";
const NOTHING_YET: &str = "Nothing recorded yet";
const STARTING: &str = "Rewind is still starting the recording.";
const PAUSED: &str = "Recording is paused";
const RESUME_FIRST: &str = "Resume it from the tray icon to save clips.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Saved,
    Failed,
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

    pub fn nothing_recorded() -> Self {
        Self::failure(NOTHING_YET, STARTING)
    }

    pub fn paused() -> Self {
        Self::failure(PAUSED, RESUME_FIRST)
    }

    fn failure(title: &str, detail: &str) -> Self {
        Self {
            kind: BannerKind::Failed,
            title: title.to_owned(),
            detail: detail.to_owned(),
        }
    }
}

pub fn length_text(length: Duration) -> String {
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
        assert_eq!(BannerMessage::nothing_recorded().kind, BannerKind::Failed);
        assert_eq!(BannerMessage::paused().title, "Recording is paused");
    }
}
