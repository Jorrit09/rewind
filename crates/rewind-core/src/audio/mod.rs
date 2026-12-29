mod stamper;

pub use stamper::{AudioStamper, FormatMismatch};

use std::time::Duration;

use crate::time::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    pub const STANDARD: Self = Self {
        sample_rate: 48_000,
        channels: 2,
    };

    pub(crate) fn frames_to_ticks(self, frames: u64) -> u64 {
        frames.saturating_mul(TICKS_PER_SECOND) / u64::from(self.sample_rate.max(1))
    }

    pub fn frames_to_duration(self, frames: u64) -> Duration {
        Duration::from_nanos(self.frames_to_ticks(frames).saturating_mul(100))
    }

    /// Whole frames that fit in the span from `from` to `to`, rounded to the nearest frame.
    pub fn frames_between(self, from: Timestamp, to: Timestamp) -> u64 {
        let ticks = to.ticks().saturating_sub(from.ticks());
        let rate = u64::from(self.sample_rate);
        (u128::from(ticks) * u128::from(rate) + u128::from(TICKS_PER_SECOND / 2))
            .checked_div(u128::from(TICKS_PER_SECOND))
            .and_then(|frames| u64::try_from(frames).ok())
            .unwrap_or(u64::MAX)
    }
}

const TICKS_PER_SECOND: u64 = 10_000_000;

/// Everything the speakers play. The game and the rest are only apart while a game is open.
pub const SYSTEM_TRACK: usize = 0;
pub const MICROPHONE_TRACK: usize = 1;
pub const GAME_TRACK: usize = 2;
pub const OTHER_TRACK: usize = 3;
pub const TRACK_COUNT: usize = 4;

pub const MIXED_TRACK_NAME: &str = "All sound";
/// The mix in clips from before the other sound had its own track.
pub const OLD_MIXED_TRACK_NAME: &str = "Game and microphone";
pub const GAME_TRACK_NAME: &str = "Game";
pub const OTHER_TRACK_NAME: &str = "Other sound";
pub const MICROPHONE_TRACK_NAME: &str = "Microphone";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_math_at_48_khz() {
        let format = AudioFormat::STANDARD;
        assert_eq!(format.frames_to_ticks(480), 100_000);
        assert_eq!(format.frames_to_duration(48_000), Duration::from_secs(1));
        let start = Timestamp::from_ticks(1_000);
        assert_eq!(
            format.frames_between(start, Timestamp::from_ticks(101_000)),
            480
        );
        assert_eq!(
            format.frames_between(start, Timestamp::from_ticks(1_104)),
            0
        );
        assert_eq!(
            format.frames_between(start, Timestamp::from_ticks(1_105)),
            1
        );
        assert_eq!(format.frames_between(start, start), 0);
        assert_eq!(
            format.frames_between(Timestamp::from_ticks(5_000), start),
            0
        );
    }
}
