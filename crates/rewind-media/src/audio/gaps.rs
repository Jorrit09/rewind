use rewind_core::audio::AudioFormat;
use rewind_core::buffer::AudioPacket;
use rewind_core::time::Timestamp;

pub fn fill_gaps(
    packets: &[AudioPacket],
    format: AudioFormat,
    start: Timestamp,
    end: Timestamp,
) -> Vec<f32> {
    let channels = usize::from(format.channels);
    let frames = usize::try_from(format.frames_between(start, end)).unwrap_or(usize::MAX);
    let mut pcm = vec![0.0; frames.saturating_mul(channels)];
    for packet in packets {
        let (offset, skip) = if packet.pts >= start {
            (format.frames_between(start, packet.pts), 0)
        } else {
            (0, format.frames_between(packet.pts, start))
        };
        let offset = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .saturating_mul(channels);
        let skip = usize::try_from(skip)
            .unwrap_or(usize::MAX)
            .saturating_mul(channels);
        let (Some(source), Some(target)) = (packet.data.get(skip..), pcm.get_mut(offset..)) else {
            continue;
        };
        let len = source.len().min(target.len());
        target[..len].copy_from_slice(&source[..len]);
    }
    pcm
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const MS: u64 = 10_000;

    fn packet(at_ms: u64, frames: usize, value: f32) -> AudioPacket {
        AudioPacket::audio(
            Timestamp::from_ticks(at_ms * MS),
            Duration::from_micros(frames as u64 * 1_000_000 / 48_000),
            vec![value; frames * 2].into(),
        )
    }

    fn at(ms: u64) -> Timestamp {
        Timestamp::from_ticks(ms * MS)
    }

    #[test]
    fn gaps_become_silence() {
        let packets = [packet(0, 480, 1.0), packet(20, 480, 2.0)];
        let pcm = fill_gaps(&packets, AudioFormat::STANDARD, at(0), at(40));
        assert_eq!(pcm.len(), 1920 * 2);
        assert!(pcm[..960].iter().all(|&s| s == 1.0));
        assert!(pcm[960..1920].iter().all(|&s| s == 0.0));
        assert!(pcm[1920..2880].iter().all(|&s| s == 2.0));
        assert!(pcm[2880..].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn packets_are_clipped_to_the_range() {
        let packets = [packet(0, 960, 1.0), packet(15, 960, 2.0)];
        let pcm = fill_gaps(&packets, AudioFormat::STANDARD, at(10), at(20));
        assert_eq!(pcm.len(), 960);
        assert!(pcm[..480].iter().all(|&s| s == 1.0));
        assert!(pcm[480..].iter().all(|&s| s == 2.0));
    }

    #[test]
    fn no_packets_or_empty_range() {
        let pcm = fill_gaps(&[], AudioFormat::STANDARD, at(0), at(10));
        assert_eq!(pcm, vec![0.0; 960]);
        assert!(fill_gaps(&[packet(0, 480, 1.0)], AudioFormat::STANDARD, at(10), at(5)).is_empty());
        let outside = fill_gaps(
            &[packet(100, 480, 1.0)],
            AudioFormat::STANDARD,
            at(0),
            at(10),
        );
        assert!(outside.iter().all(|&s| s == 0.0));
    }
}
