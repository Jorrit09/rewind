use std::f32::consts::TAU;

use crate::banner::BannerKind;

const SAMPLE_RATE: u32 = 48_000;
const NOTE_GAP: f32 = 0.09;
const NOTE_LENGTH: f32 = 0.22;
const ATTACK: f32 = 0.004;
const DECAY: f32 = 0.06;
const PEAK: f32 = 0.3;
const OVERTONE: f32 = 0.25;

/// A short two note sound that confirms a save when the banner cannot be seen,
/// rising when the clip was saved and falling when it was not. A complete WAV file.
pub fn wav(kind: BannerKind) -> Option<Vec<u8>> {
    let notes = match kind {
        BannerKind::Saved => [880.0, 1318.5],
        BannerKind::Failed => [659.3, 440.0],
        BannerKind::Setup => return None,
    };
    Some(encode(&samples(notes)))
}

fn samples(notes: [f32; 2]) -> Vec<i16> {
    let length = NOTE_GAP + NOTE_LENGTH;
    let count = (length * SAMPLE_RATE as f32) as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let value: f32 = notes
                .iter()
                .enumerate()
                .map(|(n, &frequency)| note(t - n as f32 * NOTE_GAP, frequency))
                .sum();
            (value * PEAK * f32::from(i16::MAX)) as i16
        })
        .collect()
}

fn note(t: f32, frequency: f32) -> f32 {
    if !(0.0..NOTE_LENGTH).contains(&t) {
        return 0.0;
    }
    let attack = (t / ATTACK).min(1.0);
    let release = ((NOTE_LENGTH - t) / ATTACK).min(1.0);
    let envelope = attack * release * (-t / DECAY).exp();
    let tone = (TAU * frequency * t).sin() + OVERTONE * (2.0 * TAU * frequency * t).sin();
    envelope * tone / (1.0 + OVERTONE)
}

fn encode(samples: &[i16]) -> Vec<u8> {
    let data_len = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX);
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(wav: &[u8]) -> Vec<i16> {
        wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    #[test]
    fn the_sound_is_a_valid_wav_file() {
        let wav = wav(BannerKind::Saved).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        let riff_len = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff_len, wav.len() - 8);
        assert_eq!(data_len, wav.len() - 44);
    }

    #[test]
    fn the_sound_is_short_and_not_loud() {
        for kind in [BannerKind::Saved, BannerKind::Failed] {
            let samples = pcm(&wav(kind).unwrap());
            let seconds = samples.len() as f32 / SAMPLE_RATE as f32;
            assert!((0.25..0.4).contains(&seconds), "{seconds} s");
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!(peak > 2_000, "audible: {peak}");
            assert!(
                f32::from(peak) <= PEAK * f32::from(i16::MAX) + 1.0,
                "{peak}"
            );
        }
    }

    #[test]
    fn the_sound_starts_and_ends_in_silence_so_it_does_not_click() {
        let samples = pcm(&wav(BannerKind::Saved).unwrap());
        assert!(samples[0].unsigned_abs() < 50);
        assert!(samples.last().unwrap().unsigned_abs() < 50);
    }

    #[test]
    fn saved_and_failed_sound_different_and_setup_has_none() {
        assert_ne!(wav(BannerKind::Saved), wav(BannerKind::Failed));
        assert!(wav(BannerKind::Setup).is_none());
    }
}
