pub const RECORDER_INSTANCE: &str = "Rewind.Recorder";
pub const APP_INSTANCE: &str = "Rewind.App";
/// Held by the app while the user chooses a hotkey: no key press saves a clip then.
pub const HOTKEY_CHOICE: &str = "Rewind.HotkeyChoice";
pub const APP_EXE: &str = "rewind-ui.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderStatus {
    Recording,
    Paused,
    Error,
}

impl RecorderStatus {
    pub fn of(paused: bool, capturing: bool, encoder_failed: bool) -> Self {
        if paused {
            Self::Paused
        } else if !capturing || encoder_failed {
            Self::Error
        } else {
            Self::Recording
        }
    }

    /// The number that stands for a status between processes; 0 means no answer.
    pub fn code(self) -> usize {
        match self {
            Self::Recording => 1,
            Self::Paused => 2,
            Self::Error => 3,
        }
    }

    pub fn from_code(code: usize) -> Option<Self> {
        [Self::Recording, Self::Paused, Self::Error]
            .into_iter()
            .find(|status| status.code() == code)
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Recording => "Recording",
            Self::Paused => "Paused",
            Self::Error => "Not recording. The log has the details.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_survives_the_trip_between_processes() {
        for status in [
            RecorderStatus::Recording,
            RecorderStatus::Paused,
            RecorderStatus::Error,
        ] {
            assert_eq!(RecorderStatus::from_code(status.code()), Some(status));
        }
        assert_eq!(RecorderStatus::from_code(0), None);
        assert_eq!(RecorderStatus::from_code(9), None);
    }

    #[test]
    fn pausing_wins_over_problems() {
        assert_eq!(
            RecorderStatus::of(false, true, false),
            RecorderStatus::Recording
        );
        assert_eq!(
            RecorderStatus::of(true, false, true),
            RecorderStatus::Paused
        );
        assert_eq!(
            RecorderStatus::of(false, false, false),
            RecorderStatus::Error
        );
        assert_eq!(RecorderStatus::of(false, true, true), RecorderStatus::Error);
    }
}
