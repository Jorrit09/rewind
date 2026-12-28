use std::ffi::CStr;
use std::path::Path;

use rewind_core::audio::{
    AudioFormat, GAME_TRACK_NAME, MICROPHONE_TRACK_NAME, MIXED_TRACK_NAME, OLD_MIXED_TRACK_NAME,
    OTHER_TRACK_NAME,
};
use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::{AVFormatContextInput, AVStreamRef};
use rsmpeg::avutil::{AVChannelLayout, AVFrame};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swresample::SwrContext;

use super::PlayerError;
use crate::source;

/// A sound with its own volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundTrack {
    Game,
    Other,
    Microphone,
}

impl SoundTrack {
    pub const COUNT: usize = 3;
    /// What a track without a known name counts as, in this order.
    const UNNAMED: [Self; Self::COUNT] = [Self::Game, Self::Microphone, Self::Other];

    fn named(name: &[u8]) -> Option<Self> {
        [
            (GAME_TRACK_NAME, Self::Game),
            (OTHER_TRACK_NAME, Self::Other),
            (MICROPHONE_TRACK_NAME, Self::Microphone),
        ]
        .into_iter()
        .find_map(|(known, track)| (known.as_bytes() == name).then_some(track))
    }
}

/// A track that is decoded: one of the sounds, or `None` for all of them mixed.
pub(super) type Part = Option<SoundTrack>;

pub(super) const MAX_PARTS: usize = SoundTrack::COUNT + 1;
pub(super) const CHANNELS: usize = AudioFormat::STANDARD.channels as usize;
pub(super) const RATE: f64 = AudioFormat::STANDARD.sample_rate as f64;

struct Track {
    index: usize,
    part: Part,
    decoder: AVCodecContext,
    base: ffi::AVRational,
    resampler: Option<((i32, i32, i32), SwrContext)>,
    /// Interleaved stereo that waits for the other tracks.
    waiting: Vec<f32>,
    /// Nothing decoded yet since the last seek.
    fresh: bool,
}

/// The sound of a clip, with its tracks side by side in step.
pub(super) struct AudioReader {
    input: AVFormatContextInput,
    tracks: Vec<Track>,
    start: f64,
    /// Where the last seek went, in seconds.
    from: f64,
}

impl AudioReader {
    /// `None` for a clip without sound.
    pub fn open(path: &Path) -> Result<Option<Self>, PlayerError> {
        let mut input = source::open(path)?;
        let chosen = choose(&input);
        source::keep_streams(&mut input, |stream| {
            chosen.iter().any(|(index, _)| *index == stream)
        });
        let mut tracks = Vec::new();
        for (index, part) in chosen {
            match Track::open(&input.streams()[index], index, part) {
                Ok(track) => tracks.push(track),
                Err(error) => tracing::warn!("cannot play a sound track: {error}"),
            }
        }
        Ok((!tracks.is_empty()).then(|| Self {
            start: source::start(&input),
            input,
            tracks,
            from: 0.0,
        }))
    }

    /// The tracks in the order in which [`next`](Self::next) gives them.
    pub fn parts(&self) -> Vec<Part> {
        self.tracks.iter().map(|track| track.part).collect()
    }

    /// Channels in what [`next`](Self::next) gives: stereo for each track.
    pub fn channels(&self) -> usize {
        self.tracks.len() * CHANNELS
    }

    pub fn seek(&mut self, at: f64) -> Result<(), PlayerError> {
        source::seek(&mut self.input, at)?;
        for track in &mut self.tracks {
            track.decoder.flush_buffers();
            track.waiting.clear();
            track.resampler = None;
            track.fresh = true;
        }
        self.from = at;
        Ok(())
    }

    /// The next samples, which follow the last ones, or `None` at the end.
    pub fn next(&mut self) -> Result<Option<Vec<f32>>, PlayerError> {
        loop {
            let ready = self.ready();
            if ready > 0 {
                return Ok(Some(self.take(ready)));
            }
            let Some(packet) = self.input.read_packet()? else {
                let rest = self.tracks.iter().map(|track| track.waiting.len()).max();
                let rest = rest.unwrap_or(0) / CHANNELS;
                return Ok((rest > 0).then(|| self.take(rest)));
            };
            let from = self.from;
            let start = self.start;
            let track = self
                .tracks
                .iter_mut()
                .find(|track| usize::try_from(packet.stream_index) == Ok(track.index));
            if let Some(track) = track {
                match track.decoder.send_packet(Some(&packet)) {
                    Ok(()) => track.decode(from, start)?,
                    Err(error) => tracing::debug!("skipping damaged sound: {error}"),
                }
            }
        }
    }

    /// How much every track has, so the tracks stay in step. A track that lags far behind has a
    /// gap or has ended, and is silent there.
    fn ready(&self) -> usize {
        let lengths = self.tracks.iter().map(|t| t.waiting.len() / CHANNELS);
        let least = lengths.clone().min().unwrap_or(0);
        let most = lengths.max().unwrap_or(0);
        if least == 0 && most > RATE as usize {
            most
        } else {
            least
        }
    }

    fn take(&mut self, samples: usize) -> Vec<f32> {
        let width = self.channels();
        let mut mixed = vec![0.0; samples * width];
        for (place, track) in self.tracks.iter_mut().enumerate() {
            let have = (samples * CHANNELS).min(track.waiting.len());
            for (index, value) in track.waiting.drain(..have).enumerate() {
                let (sample, channel) = (index / CHANNELS, index % CHANNELS);
                mixed[sample * width + place * CHANNELS + channel] = value;
            }
        }
        mixed
    }
}

impl Track {
    fn open(stream: &AVStreamRef, index: usize, part: Part) -> Result<Self, PlayerError> {
        let codecpar = stream.codecpar();
        let codec =
            AVCodec::find_decoder(codecpar.codec_id).ok_or(PlayerError::Missing("decoder"))?;
        let mut decoder = AVCodecContext::new(&codec);
        decoder.apply_codecpar(&codecpar)?;
        decoder.set_pkt_timebase(stream.time_base);
        decoder.open(None)?;
        Ok(Self {
            index,
            part,
            decoder,
            base: stream.time_base,
            resampler: None,
            waiting: Vec::new(),
            fresh: true,
        })
    }

    fn decode(&mut self, from: f64, start: f64) -> Result<(), PlayerError> {
        loop {
            match self.decoder.receive_frame() {
                Ok(frame) => {
                    let time = source::seconds(frame.best_effort_timestamp, self.base) - start;
                    let samples = self.resample(&frame)?;
                    self.place(&samples, time - from);
                }
                Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => {
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Puts the first samples after a seek where they belong, `offset` seconds after the point
    /// that was asked for. After that, samples simply follow each other.
    fn place(&mut self, samples: &[f32], offset: f64) {
        if !self.fresh {
            self.waiting.extend_from_slice(samples);
            return;
        }
        let offset = (offset * RATE).round() as i64;
        if offset >= 0 {
            let silence = usize::try_from(offset).unwrap_or(0) * CHANNELS;
            self.waiting.resize(silence, 0.0);
            self.waiting.extend_from_slice(samples);
            self.fresh = false;
            return;
        }
        let early = usize::try_from(-offset).unwrap_or(usize::MAX);
        if let Some(rest) = samples.get(early.saturating_mul(CHANNELS)..)
            && !rest.is_empty()
        {
            self.waiting.extend_from_slice(rest);
            self.fresh = false;
        }
    }

    fn resample(&mut self, frame: &AVFrame) -> Result<Vec<f32>, PlayerError> {
        let shape = (
            frame.format,
            frame.sample_rate,
            frame.ch_layout().nb_channels,
        );
        if self.resampler.as_ref().is_none_or(|(old, _)| *old != shape) {
            let mut resampler = SwrContext::new(
                &AVChannelLayout::from_nb_channels(CHANNELS as i32),
                ffi::AV_SAMPLE_FMT_FLT,
                RATE as i32,
                &frame.ch_layout(),
                frame.format,
                frame.sample_rate,
            )?;
            resampler.init()?;
            self.resampler = Some((shape, resampler));
        }
        let Some((_, resampler)) = &mut self.resampler else {
            return Err(PlayerError::Missing("resampler"));
        };
        let room = resampler.get_out_samples(frame.nb_samples).max(0);
        let mut samples = vec![0.0_f32; usize::try_from(room).unwrap_or(0) * CHANNELS];
        let mut out = samples.as_mut_ptr().cast::<u8>();
        let count = unsafe {
            resampler.convert(
                &mut out,
                room,
                frame.extended_data.cast_const().cast(),
                frame.nb_samples,
            )?
        };
        samples.truncate(usize::try_from(count).unwrap_or(0) * CHANNELS);
        Ok(samples)
    }
}

/// Every sound on its own, and the mix of them when there is more than one.
fn choose(input: &AVFormatContextInput) -> Vec<(usize, Part)> {
    let names = input
        .streams()
        .iter()
        .enumerate()
        .filter(|(_, stream)| stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_AUDIO)
        .map(|(index, stream)| (index, name(stream)))
        .collect();
    parts(names)
}

fn parts(names: Vec<(usize, Vec<u8>)>) -> Vec<(usize, Part)> {
    let alone = names.len() == 1;
    let mut chosen: Vec<(usize, Part)> = Vec::new();
    for (index, name) in names {
        let mix = [MIXED_TRACK_NAME, OLD_MIXED_TRACK_NAME]
            .iter()
            .any(|known| known.as_bytes() == name);
        let taken = |part: Part| chosen.iter().any(|(_, other)| *other == part);
        if mix && !alone {
            if !taken(None) {
                chosen.push((index, None));
            }
            continue;
        }
        let track = SoundTrack::named(&name)
            .into_iter()
            .chain(SoundTrack::UNNAMED)
            .find(|track| !taken(Some(*track)));
        if let Some(track) = track {
            chosen.push((index, Some(track)));
        }
    }
    chosen
}

fn name(stream: &AVStreamRef) -> Vec<u8> {
    let read = |key: &CStr| {
        let metadata = stream.metadata()?;
        let entry = metadata.get(key, None, 0)?;
        Some(entry.value().to_bytes().to_vec())
    };
    let known = |name: &Vec<u8>| {
        SoundTrack::named(name).is_some()
            || *name == MIXED_TRACK_NAME.as_bytes()
            || *name == OLD_MIXED_TRACK_NAME.as_bytes()
    };
    let names = [read(c"handler_name"), read(c"title")];
    names.into_iter().flatten().find(known).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(names: &[&str]) -> Vec<Part> {
        let names = names.iter().map(|name| name.as_bytes().to_vec());
        parts(names.enumerate().collect())
            .into_iter()
            .map(|(_, part)| part)
            .collect()
    }

    #[test]
    fn tracks_are_known_by_name() {
        use SoundTrack::{Game, Microphone, Other};
        assert_eq!(
            found(&["All sound", "Game", "Other sound", "Microphone"]),
            [None, Some(Game), Some(Other), Some(Microphone)]
        );
        assert_eq!(
            found(&["Game and microphone", "Game", "Microphone"]),
            [None, Some(Game), Some(Microphone)]
        );
        assert_eq!(found(&["Other sound"]), [Some(Other)]);
    }

    #[test]
    fn other_clips_play_too() {
        use SoundTrack::{Game, Microphone, Other};
        assert_eq!(found(&["All sound"]), [Some(Game)]);
        assert_eq!(found(&["", ""]), [Some(Game), Some(Microphone)]);
        assert_eq!(
            found(&["Game", "Game", "", "", ""]),
            [Some(Game), Some(Microphone), Some(Other)]
        );
        assert!(found(&[]).is_empty());
    }
}
