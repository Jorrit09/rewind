use rewind_core::audio::AudioFormat;
use rewind_core::buffer::AudioPacket;
use rewind_core::time::Timestamp;

use super::fill_gaps;

/// Windows skips a few milliseconds when a program starts or stops playing. Anything longer
/// means that the game was not known yet, or no longer open.
const NOT_SPLIT_MS: usize = 100;

/// The game and the other sound. Where they were not recorded apart, all sound counts as other.
pub(crate) fn split(
    system: &[f32],
    game: &[AudioPacket],
    other: &[AudioPacket],
    format: AudioFormat,
    start: Timestamp,
    end: Timestamp,
) -> Option<(Vec<f32>, Vec<f32>)> {
    let within = |packets: &[AudioPacket]| packets.iter().any(|p| p.end() > start && p.pts < end);
    if !within(game) || !within(other) {
        return None;
    }
    let mut rest = fill_gaps(other, format, start, end);
    let channels = usize::from(format.channels);
    let longest = format.sample_rate as usize * NOT_SPLIT_MS / 1000 * channels;
    let place = |at| {
        let frames = usize::try_from(format.frames_between(start, at)).unwrap_or(usize::MAX);
        frames.saturating_mul(channels).min(rest.len())
    };
    let mut gaps = Vec::new();
    let mut covered = 0;
    for packet in other {
        gaps.push(covered..place(packet.pts));
        covered = covered.max(place(packet.end()));
    }
    gaps.push(covered..rest.len());
    for gap in gaps.into_iter().filter(|gap| gap.len() > longest) {
        if let (Some(target), Some(source)) = (rest.get_mut(gap.clone()), system.get(gap)) {
            target.copy_from_slice(source);
        }
    }
    Some((fill_gaps(game, format, start, end), rest))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const FORMAT: AudioFormat = AudioFormat::STANDARD;
    const SAMPLES_PER_MS: usize = 96;

    fn at(ms: u64) -> Timestamp {
        Timestamp::from_ticks(ms * 10_000)
    }

    fn packets(ms: std::ops::Range<u64>, value: f32) -> Vec<AudioPacket> {
        ms.step_by(10)
            .map(|ms| {
                AudioPacket::audio(at(ms), Duration::from_millis(10), vec![value; 960].into())
            })
            .collect()
    }

    fn halves(game: &[AudioPacket], other: &[AudioPacket]) -> Option<(Vec<f32>, Vec<f32>)> {
        let system = vec![0.9; 1000 * SAMPLES_PER_MS];
        split(&system, game, other, FORMAT, at(0), at(1000))
    }

    #[test]
    fn a_clip_without_a_game_is_not_split() {
        assert_eq!(halves(&[], &[]), None);
        assert_eq!(halves(&packets(0..1000, 0.1), &[]), None);
        let late = packets(2000..2100, 0.1);
        assert_eq!(halves(&late, &late), None);
    }

    #[test]
    fn a_whole_clip_with_a_game_keeps_both_as_they_are() {
        let (game, other) = halves(&packets(0..1000, 0.1), &packets(0..1000, 0.2)).unwrap();
        assert!(game.iter().all(|&s| s == 0.1));
        assert!(other.iter().all(|&s| s == 0.2));
    }

    #[test]
    fn sound_from_before_and_after_the_game_is_other_sound() {
        let (game, other) = halves(&packets(400..700, 0.1), &packets(400..700, 0.2)).unwrap();
        let at = |ms: usize| ms * SAMPLES_PER_MS;
        assert!(game[..at(400)].iter().all(|&s| s == 0.0));
        assert!(other[..at(400)].iter().all(|&s| s == 0.9));
        assert!(other[at(400)..at(700)].iter().all(|&s| s == 0.2));
        assert!(other[at(700)..].iter().all(|&s| s == 0.9));
    }

    #[test]
    fn a_short_gap_does_not_let_the_game_through() {
        let mut other = packets(0..500, 0.2);
        other.extend(packets(520..1000, 0.2));
        let (_, other) = halves(&packets(0..1000, 0.1), &other).unwrap();
        assert!(other.iter().all(|&s| s == 0.2 || s == 0.0));
    }
}
