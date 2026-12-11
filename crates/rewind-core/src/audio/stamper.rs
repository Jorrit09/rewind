use std::time::Duration;

use super::AudioFormat;
use crate::buffer::AudioPacket;
use crate::platform::AudioChunk;
use crate::time::Timestamp;

const RESYNC: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("audio chunk is {got:?}, track is {expected:?}")]
pub struct FormatMismatch {
    pub expected: AudioFormat,
    pub got: AudioFormat,
}

/// Gives audio chunks gapless, increasing timestamps. Device timestamps jitter, so a chunk
/// follows the previous one unless the device reports a gap, an overlap or a discontinuity.
#[derive(Debug, Clone)]
pub struct AudioStamper {
    format: AudioFormat,
    anchor: Option<Anchor>,
    resync: bool,
}

#[derive(Debug, Clone, Copy)]
struct Anchor {
    start: Timestamp,
    frames: u64,
}

impl Anchor {
    fn end(self, format: AudioFormat) -> Timestamp {
        Timestamp::from_ticks(
            self.start
                .ticks()
                .saturating_add(format.frames_to_ticks(self.frames)),
        )
    }
}

impl AudioStamper {
    pub fn new(format: AudioFormat) -> Self {
        Self {
            format,
            anchor: None,
            resync: false,
        }
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    /// Call after switching devices: the next chunk starts at its own timestamp.
    pub fn resync(&mut self) {
        self.resync = true;
    }

    pub fn stamp(&mut self, chunk: &AudioChunk<'_>) -> Result<Option<AudioPacket>, FormatMismatch> {
        let got = AudioFormat {
            sample_rate: chunk.sample_rate,
            channels: chunk.channels,
        };
        if got != self.format {
            return Err(FormatMismatch {
                expected: self.format,
                got,
            });
        }
        let channels = usize::from(self.format.channels);
        let mut samples = &chunk.samples[..chunk.samples.len() / channels * channels];

        let mut anchor = match self.anchor {
            None => Anchor {
                start: chunk.timestamp,
                frames: 0,
            },
            Some(anchor) => {
                let next = anchor.end(self.format);
                let off = if chunk.timestamp >= next {
                    chunk.timestamp.duration_since(next)
                } else {
                    next.duration_since(chunk.timestamp)
                };
                if !(self.resync || chunk.discontinuity || off > RESYNC) {
                    anchor
                } else if chunk.timestamp >= next {
                    Anchor {
                        start: chunk.timestamp,
                        frames: 0,
                    }
                } else {
                    let overlap = self.format.frames_between(chunk.timestamp, next);
                    let skip = usize::try_from(overlap)
                        .unwrap_or(usize::MAX)
                        .saturating_mul(channels);
                    samples = samples.get(skip..).unwrap_or_default();
                    anchor
                }
            }
        };
        if samples.is_empty() {
            return Ok(None);
        }
        self.resync = false;

        let start = anchor.end(self.format);
        anchor.frames = anchor
            .frames
            .saturating_add(u64::try_from(samples.len() / channels).unwrap_or(u64::MAX));
        let next = anchor.end(self.format);
        self.anchor = Some(anchor);
        Ok(Some(AudioPacket::audio(
            start,
            next.duration_since(start),
            samples.into(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 10_000;

    fn chunk(samples: &[f32], at_ms: u64, discontinuity: bool) -> AudioChunk<'_> {
        AudioChunk {
            samples,
            channels: 2,
            sample_rate: 48_000,
            timestamp: Timestamp::from_ticks(at_ms * MS),
            discontinuity,
        }
    }

    fn stamp(stamper: &mut AudioStamper, chunk: AudioChunk<'_>) -> Option<AudioPacket> {
        stamper.stamp(&chunk).unwrap()
    }

    #[test]
    fn jitter_is_smoothed_away() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let ten_ms = vec![0.5; 960];
        let first = stamp(&mut stamper, chunk(&ten_ms, 100, false)).unwrap();
        let second = stamp(&mut stamper, chunk(&ten_ms, 113, false)).unwrap();
        let third = stamp(&mut stamper, chunk(&ten_ms, 117, false)).unwrap();
        assert_eq!(first.pts.ticks(), 100 * MS);
        assert_eq!(first.duration, Duration::from_millis(10));
        assert_eq!(second.pts, first.end());
        assert_eq!(third.pts, second.end());
    }

    #[test]
    fn a_silent_gap_keeps_the_device_time() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let ten_ms = vec![0.5; 960];
        stamp(&mut stamper, chunk(&ten_ms, 100, false));
        let after = stamp(&mut stamper, chunk(&ten_ms, 2_000, false)).unwrap();
        assert_eq!(after.pts.ticks(), 2_000 * MS);
    }

    #[test]
    fn a_discontinuity_resyncs_even_when_close() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let ten_ms = vec![0.5; 960];
        stamp(&mut stamper, chunk(&ten_ms, 100, false));
        let after = stamp(&mut stamper, chunk(&ten_ms, 115, true)).unwrap();
        assert_eq!(after.pts.ticks(), 115 * MS);
    }

    #[test]
    fn overlap_is_cut_so_time_never_runs_back() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let ten_ms: Vec<f32> = (0..960).map(|i| i as f32).collect();
        stamp(&mut stamper, chunk(&ten_ms, 1_000, false));
        let overlapping = stamp(&mut stamper, chunk(&ten_ms, 975, true));
        assert!(overlapping.is_none());
        let partly = stamp(&mut stamper, chunk(&ten_ms, 1_005, true)).unwrap();
        assert_eq!(partly.pts.ticks(), 1_010 * MS);
        assert_eq!(partly.duration, Duration::from_millis(5));
        assert_eq!(partly.data[0], 480.0);
    }

    #[test]
    fn resync_after_a_device_switch() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let ten_ms = vec![0.5; 960];
        stamp(&mut stamper, chunk(&ten_ms, 100, false));
        stamper.resync();
        let after = stamp(&mut stamper, chunk(&ten_ms, 115, false)).unwrap();
        assert_eq!(after.pts.ticks(), 115 * MS);
        let next = stamp(&mut stamper, chunk(&ten_ms, 127, false)).unwrap();
        assert_eq!(next.pts.ticks(), 125 * MS);
    }

    #[test]
    fn empty_and_partial_frames() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        assert!(stamp(&mut stamper, chunk(&[], 100, false)).is_none());
        assert!(stamp(&mut stamper, chunk(&[0.1], 100, false)).is_none());
        let odd = stamp(&mut stamper, chunk(&[0.1, 0.2, 0.3], 100, false)).unwrap();
        assert_eq!(odd.data.len(), 2);
    }

    #[test]
    fn odd_packet_sizes_do_not_drift() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let sizes = [479usize, 480, 481];
        let mut frames = 0u64;
        let mut last = None;
        for i in 0..30_000u64 {
            let size = sizes[(i % 3) as usize];
            let samples = vec![0.0; size * 2];
            let at = 1_000 * MS + i * 100_000;
            let packet = stamp(&mut stamper, chunk(&samples, at / MS, false)).unwrap();
            if let Some(end) = last {
                assert_eq!(packet.pts, end);
            }
            last = Some(packet.end());
            frames += size as u64;
        }
        let expected = 1_000 * MS + AudioFormat::STANDARD.frames_to_ticks(frames);
        assert_eq!(last.unwrap().ticks(), expected);
    }

    #[test]
    fn other_formats_are_rejected() {
        let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
        let mut mono = chunk(&[0.0; 480], 100, false);
        mono.channels = 1;
        assert!(stamper.stamp(&mono).is_err());
    }
}
