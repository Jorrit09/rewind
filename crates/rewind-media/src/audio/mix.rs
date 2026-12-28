use rewind_core::audio::{
    GAME_TRACK_NAME, MICROPHONE_TRACK_NAME, MIXED_TRACK_NAME, OTHER_TRACK_NAME,
};

const KNEE: f32 = 0.8;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NamedTrack {
    pub name: &'static str,
    pub pcm: Vec<f32>,
}

/// The sound of a clip, all of the same length.
#[derive(Debug, Default)]
pub(crate) struct Sources {
    pub system: Vec<f32>,
    /// The game and the other sound, when a game was open.
    pub split: Option<(Vec<f32>, Vec<f32>)>,
    pub microphone: Option<Vec<f32>>,
}

/// With more than one source the mix comes first, as players pick the first track, followed by
/// each source on its own for editing.
pub(crate) fn arrange(sources: Sources) -> Vec<NamedTrack> {
    let named = |name, pcm| NamedTrack { name, pcm };
    let Sources {
        system,
        split,
        microphone,
    } = sources;
    let mut tracks = Vec::new();
    let mixed = match &microphone {
        Some(microphone) => Some(mix(&system, microphone)),
        None => split.is_some().then(|| system.clone()),
    };
    tracks.extend(mixed.map(|pcm| named(MIXED_TRACK_NAME, pcm)));
    match split {
        Some((game, other)) => {
            tracks.push(named(GAME_TRACK_NAME, game));
            tracks.push(named(OTHER_TRACK_NAME, other));
        }
        None => tracks.push(named(OTHER_TRACK_NAME, system)),
    }
    tracks.extend(microphone.map(|pcm| named(MICROPHONE_TRACK_NAME, pcm)));
    tracks
}

fn mix(a: &[f32], b: &[f32]) -> Vec<f32> {
    let sample = |pcm: &[f32], index: usize| pcm.get(index).copied().unwrap_or(0.0);
    (0..a.len().max(b.len()))
        .map(|index| limit(sample(a, index) + sample(b, index)))
        .collect()
}

/// Leaves normal levels untouched and bends peaks smoothly below full scale instead of clipping.
pub(crate) fn limit(sample: f32) -> f32 {
    if sample.is_nan() {
        return 0.0;
    }
    let level = sample.abs();
    if level <= KNEE {
        return sample;
    }
    let over = (level - KNEE) / (1.0 - KNEE);
    (KNEE + (1.0 - KNEE) * over.tanh()).copysign(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_sources_add_up_exactly() {
        assert_eq!(mix(&[0.1, -0.2, 0.0], &[0.3, 0.1, -0.5]), [0.4, -0.1, -0.5]);
    }

    #[test]
    fn loud_sources_never_clip() {
        for (a, b) in [(1.0, 1.0), (-1.0, -1.0), (0.9, 0.5), (f32::INFINITY, 0.0)] {
            let mixed = mix(&[a], &[b])[0];
            assert!(mixed.abs() <= 1.0, "{a} + {b} = {mixed}");
            assert_eq!(mixed.signum(), (a + b).signum());
        }
        assert_eq!(mix(&[f32::NAN], &[0.5]), [0.0]);
    }

    #[test]
    fn limiting_is_smooth_and_keeps_order() {
        let levels: Vec<f32> = (0..=400).map(|i| i as f32 / 100.0).collect();
        let limited: Vec<f32> = levels.iter().map(|&l| limit(l)).collect();
        assert!(limited.windows(2).all(|w| w[1] >= w[0]));
        assert!((limit(KNEE + 0.001) - (KNEE + 0.001)).abs() < 0.0001);
    }

    #[test]
    fn a_shorter_source_counts_as_silence() {
        assert_eq!(mix(&[0.1, 0.2], &[0.1]), [0.2, 0.2]);
        assert!(mix(&[], &[]).is_empty());
    }

    #[test]
    fn sources_stay_in_sync_when_the_microphone_starts_late() {
        use std::time::Duration;

        use rewind_core::audio::AudioFormat;
        use rewind_core::buffer::AudioPacket;
        use rewind_core::time::Timestamp;

        use crate::audio::fill_gaps;

        let format = AudioFormat::STANDARD;
        let at = |ms: u64| Timestamp::from_ticks(ms * 10_000);
        let packet = |ms: u64, value: f32| {
            AudioPacket::audio(at(ms), Duration::from_millis(10), vec![value; 960].into())
        };
        let game = fill_gaps(&[packet(0, 0.25), packet(10, 0.25)], format, at(0), at(20));
        let microphone = fill_gaps(&[packet(10, 0.5)], format, at(0), at(20));
        let tracks = arrange(Sources {
            system: game,
            microphone: Some(microphone),
            ..Sources::default()
        });
        assert!(tracks.iter().all(|t| t.pcm.len() == 1_920));
        assert_eq!(tracks[0].pcm[0], 0.25);
        assert_eq!(tracks[0].pcm[960], 0.75);
        assert_eq!(tracks[2].pcm[959], 0.0);
        assert_eq!(tracks[2].pcm[960], 0.5);
    }

    fn names(tracks: &[NamedTrack]) -> Vec<&str> {
        tracks.iter().map(|track| track.name).collect()
    }

    #[test]
    fn one_source_is_one_track() {
        let tracks = arrange(Sources {
            system: vec![0.1],
            ..Sources::default()
        });
        assert_eq!(names(&tracks), ["Other sound"]);
    }

    #[test]
    fn the_microphone_adds_a_mix() {
        let tracks = arrange(Sources {
            system: vec![0.1, 0.2],
            split: None,
            microphone: Some(vec![0.3, 0.0]),
        });
        assert_eq!(names(&tracks), ["All sound", "Other sound", "Microphone"]);
        assert_eq!(tracks[0].pcm, mix(&[0.1, 0.2], &[0.3, 0.0]));
        assert_eq!(tracks[1].pcm, [0.1, 0.2]);
        assert_eq!(tracks[2].pcm, [0.3, 0.0]);
    }

    #[test]
    fn a_game_gets_its_own_track() {
        let sources = |microphone| Sources {
            system: vec![0.5],
            split: Some((vec![0.2], vec![0.3])),
            microphone,
        };
        let alone = arrange(sources(None));
        assert_eq!(names(&alone), ["All sound", "Game", "Other sound"]);
        assert_eq!(alone[0].pcm, [0.5]);
        let spoken = arrange(sources(Some(vec![0.1])));
        assert_eq!(
            names(&spoken),
            ["All sound", "Game", "Other sound", "Microphone"]
        );
        assert_eq!(spoken[0].pcm, [0.6]);
        assert_eq!(spoken[1].pcm, [0.2]);
        assert_eq!(spoken[2].pcm, [0.3]);
    }
}
