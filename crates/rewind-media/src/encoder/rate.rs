use super::EncoderSettings;

/// For each pixel of a 60 fps recording. More is not visible any more, only a larger clip.
const BITS_PER_PIXEL: f64 = 0.3;
/// What the longest recording may take in memory, in bytes.
const MOST_MEMORY: f64 = 2e9;

/// The most bits a second. Without one the driver picks a limit of its own that does not
/// know how large the picture is, or how long all of it stays in memory.
pub(super) fn max_bit_rate(width: u32, height: u32, settings: EncoderSettings) -> i64 {
    let pixels = f64::from(width) * f64::from(height);
    // Twice as many frames look more alike, so they do not need twice as much.
    let frames = 60.0 * (f64::from(settings.fps.max(1)) / 60.0).sqrt();
    let in_memory = MOST_MEMORY * 8.0 / settings.window.as_secs_f64().max(1.0);
    (pixels * frames * BITS_PER_PIXEL).min(in_memory) as i64
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn megabits(width: u32, height: u32, fps: u32, seconds: u64) -> i64 {
        let settings = EncoderSettings {
            fps,
            window: Duration::from_secs(seconds),
            ..EncoderSettings::default()
        };
        max_bit_rate(width, height, settings) / 1_000_000
    }

    #[test]
    fn grows_with_the_picture_and_the_frame_rate() {
        assert_eq!(megabits(1920, 1080, 60, 45), 37);
        assert_eq!(megabits(3440, 1440, 60, 45), 89);
        assert_eq!(megabits(3440, 1440, 240, 45), 178);
        assert_eq!(megabits(3840, 2160, 60, 45), 149);
    }

    #[test]
    fn a_long_recording_still_fits_in_memory() {
        assert_eq!(megabits(3840, 2160, 120, 600), 26);
        assert_eq!(megabits(1920, 1080, 60, 300), 37);
    }
}
