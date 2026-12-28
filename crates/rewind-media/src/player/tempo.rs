/// Samples per channel at 48 kHz: how much of the source plays unchanged before the next piece,
/// how long two pieces fade into each other, and how far the next piece may move to fit.
const PIECE: usize = 1_920;
const FADE: usize = 480;
const SEARCH: usize = 720;
/// Only every so many samples are compared, which finds the same place.
const COMPARE_EVERY: usize = 4;
const MOVE_EVERY: usize = 4;

/// Plays sound faster or slower without changing its pitch, by joining pieces of it where they
/// look alike.
pub(super) struct Tempo {
    speed: f64,
    channels: usize,
    input: Vec<f32>,
    /// Where the next piece starts in `input`, in samples per channel.
    next: f64,
    /// The end of the last piece, which the next one fades in over.
    tail: Vec<f32>,
}

impl Tempo {
    pub fn new(speed: f64, channels: usize) -> Self {
        Self {
            speed,
            channels: channels.max(1),
            input: Vec::new(),
            next: 0.0,
            tail: Vec::new(),
        }
    }

    /// Adds interleaved `samples` and appends what is ready to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        if (self.speed - 1.0).abs() < 1e-6 {
            out.extend_from_slice(samples);
            return;
        }
        self.input.extend_from_slice(samples);
        while self.input.len() / self.channels >= self.next as usize + SEARCH + PIECE + FADE {
            self.join(out);
        }
        let done = (self.next as usize).min(self.input.len() / self.channels);
        self.input.drain(..done * self.channels);
        self.next -= done as f64;
    }

    fn join(&mut self, out: &mut Vec<f32>) {
        let from = (self.next as usize + self.best_offset()) * self.channels;
        let (fade, piece) = (FADE * self.channels, PIECE * self.channels);
        if self.tail.is_empty() {
            out.extend_from_slice(&self.input[from..from + fade]);
        } else {
            for (index, (old, new)) in self.tail.iter().zip(&self.input[from..]).enumerate() {
                let part = (index / self.channels) as f32 / FADE as f32;
                out.push(old * (1.0 - part) + new * part);
            }
        }
        out.extend_from_slice(&self.input[from + fade..from + piece]);
        self.tail.clear();
        self.tail
            .extend_from_slice(&self.input[from + piece..from + piece + fade]);
        self.next += PIECE as f64 * self.speed;
    }

    fn best_offset(&self) -> usize {
        if self.tail.is_empty() {
            return 0;
        }
        let start = self.next as usize;
        let likeness = |offset: usize| {
            let (mut same, mut energy) = (0.0_f32, 1e-9_f32);
            for sample in (0..FADE).step_by(COMPARE_EVERY) {
                let old = self.mono(&self.tail, sample);
                let new = self.mono(&self.input, start + offset + sample);
                same += old * new;
                energy += new * new;
            }
            same / energy.sqrt()
        };
        (0..SEARCH)
            .step_by(MOVE_EVERY)
            .map(|offset| (offset, likeness(offset)))
            .fold(
                (0, f32::MIN),
                |best, next| {
                    if next.1 > best.1 { next } else { best }
                },
            )
            .0
    }

    fn mono(&self, samples: &[f32], index: usize) -> f32 {
        samples[index * self.channels..][..self.channels]
            .iter()
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn tone(samples: usize, channels: usize) -> Vec<f32> {
        (0..samples)
            .flat_map(|index| {
                let value = (index as f32 * 440.0 * std::f32::consts::TAU / RATE).sin() * 0.5;
                std::iter::repeat_n(value, channels)
            })
            .collect()
    }

    fn stretch(speed: f64, input: &[f32], channels: usize) -> Vec<f32> {
        let mut tempo = Tempo::new(speed, channels);
        let mut out = Vec::new();
        for block in input.chunks(1_024 * channels) {
            tempo.push(block, &mut out);
        }
        out
    }

    fn rising_edges(samples: &[f32], channels: usize) -> usize {
        let mono: Vec<f32> = samples.iter().step_by(channels).copied().collect();
        mono.windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    #[test]
    fn normal_speed_leaves_the_sound_alone() {
        let input = tone(5_000, 2);
        assert_eq!(stretch(1.0, &input, 2), input);
    }

    #[test]
    fn length_follows_the_speed_and_the_pitch_stays() {
        for channels in [2, 4] {
            let input = tone(96_000, channels);
            for speed in [0.25, 0.5, 1.5, 2.0] {
                let out = stretch(speed, &input, channels);
                let length = (out.len() / channels) as f64;
                let expected = 96_000.0 / speed;
                assert!(
                    (length - expected).abs() < 6_000.0 / speed,
                    "{speed}: {length} samples instead of {expected}"
                );
                let pitch = rising_edges(&out, channels) as f32 * RATE / length as f32;
                assert!((pitch - 440.0).abs() < 6.0, "{speed}: {pitch} Hz");
                assert!(out.iter().all(|sample| sample.abs() <= 0.51));
                let jump = out
                    .iter()
                    .step_by(channels)
                    .zip(out.iter().step_by(channels).skip(1))
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                assert!(jump < 0.06, "{speed}: a click of {jump}");
            }
        }
    }
}
