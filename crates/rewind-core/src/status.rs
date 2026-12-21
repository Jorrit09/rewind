pub const RECORDER_INSTANCE: &str = "Rewind.Recorder";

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
