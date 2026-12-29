mod packet;
mod track;

use std::time::Duration;

pub use packet::{AudioData, AudioPacket, Packet, Payload, VideoData, VideoPacket};

use crate::time::Timestamp;
use track::Track;

const MAX_GROUP_WINDOWS: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    #[error("no segment has been started")]
    NoSegment,
    #[error("audio track {0} does not exist")]
    UnknownTrack(usize),
    #[error("packet is not newer than the one before it")]
    OutOfOrder,
}

#[derive(Debug, Clone)]
pub struct Clip<C> {
    pub config: C,
    pub video: Vec<VideoPacket>,
    pub audio: Vec<Vec<AudioPacket>>,
    pub window: Duration,
}

impl<C> Clip<C> {
    /// The keyframe that decoding starts from; it can lie before [`Clip::start`].
    pub fn first_frame(&self) -> Option<Timestamp> {
        self.video.first().map(|p| p.pts)
    }

    /// Where playback starts: exactly `window` before the end, or the first frame if that is later.
    pub fn start(&self) -> Option<Timestamp> {
        let first = self.first_frame()?;
        Some(
            self.end()
                .map_or(first, |end| first.max(end.saturating_sub(self.window))),
        )
    }

    /// The end of the newest video or sound; the last frame stays on screen until then.
    pub fn end(&self) -> Option<Timestamp> {
        let video = self.video.iter().map(Packet::end).max()?;
        let sound = self.audio.iter().flatten().map(Packet::end).max();
        Some(sound.map_or(video, |sound| video.max(sound)))
    }

    pub fn duration(&self) -> Duration {
        match (self.start(), self.end()) {
            (Some(start), Some(end)) => end.duration_since(start),
            _ => Duration::ZERO,
        }
    }
}

#[derive(Debug)]
struct Segment<C> {
    config: C,
    video: Track<VideoData>,
    waiting_for_keyframe: bool,
}

#[derive(Debug)]
pub struct ReplayBuffer<C> {
    window: Duration,
    segment: Option<Segment<C>>,
    audio: Vec<Track<AudioData>>,
}

impl<C: Clone + PartialEq> ReplayBuffer<C> {
    pub fn new(window: Duration, audio_tracks: usize) -> Self {
        let mut buffer = Self {
            window,
            segment: None,
            audio: Vec::new(),
        };
        buffer.set_audio_tracks(audio_tracks);
        buffer
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    pub fn set_window(&mut self, window: Duration) {
        self.window = window;
        self.trim();
    }

    pub(crate) fn set_audio_tracks(&mut self, count: usize) {
        self.audio.resize_with(count, Track::audio);
    }

    /// Goes on with the recording when `config` is still the same, and starts over otherwise.
    pub fn start_segment(&mut self, config: C) {
        if let Some(segment) = self.segment.as_mut().filter(|s| s.config == config) {
            segment.waiting_for_keyframe = true;
            return;
        }
        self.segment = Some(Segment {
            config,
            video: Track::video(),
            waiting_for_keyframe: true,
        });
    }

    pub fn clear_audio(&mut self, track: usize) {
        if let Some(audio) = self.audio.get_mut(track) {
            audio.clear();
        }
    }

    pub fn clear(&mut self) {
        self.segment = None;
        self.audio.iter_mut().for_each(Track::clear);
    }

    pub fn push_video(&mut self, packet: VideoPacket) -> Result<(), PushError> {
        let segment = self.segment.as_mut().ok_or(PushError::NoSegment)?;
        if segment.waiting_for_keyframe && !packet.keyframe {
            return Ok(());
        }
        let oldest = packet.dts.saturating_sub(self.window);
        if segment.waiting_for_keyframe && segment.video.last().is_some_and(|p| p.end() <= oldest) {
            segment.video.clear();
        }
        let keyframe = packet.keyframe;
        if let Err(e) = segment.video.push(packet) {
            segment.waiting_for_keyframe = true;
            return Err(e);
        }
        if keyframe {
            segment.waiting_for_keyframe = false;
        }
        self.trim();
        Ok(())
    }

    pub fn push_audio(&mut self, track: usize, packet: AudioPacket) -> Result<(), PushError> {
        let audio = self
            .audio
            .get_mut(track)
            .ok_or(PushError::UnknownTrack(track))?;
        audio.push(packet)?;
        self.trim();
        Ok(())
    }

    pub fn snapshot(&self) -> Option<Clip<C>> {
        let segment = self.segment.as_ref()?;
        let start = segment.video.front()?.pts;
        Some(Clip {
            config: segment.config.clone(),
            video: segment
                .video
                .packets()
                .filter(|p| p.pts >= start)
                .cloned()
                .collect(),
            audio: self
                .audio
                .iter()
                .map(|track| {
                    track
                        .packets()
                        .filter(|p| p.end() > start)
                        .cloned()
                        .collect()
                })
                .collect(),
            window: self.window,
        })
    }

    pub fn memory_bytes(&self) -> usize {
        let video = self.segment.as_ref().map_or(0, |s| s.video.bytes());
        video + self.audio.iter().map(Track::bytes).sum::<usize>()
    }

    fn trim(&mut self) {
        let video_newest = self
            .segment
            .as_ref()
            .and_then(|s| s.video.last())
            .map(|p| p.dts);
        let audio_newest = self
            .audio
            .iter()
            .filter_map(|t| t.last().map(|p| p.dts))
            .max();
        if let Some(newest) = video_newest.max(audio_newest) {
            self.trim_at(newest);
        }
    }

    /// Drops what is too old at `now`, also while nothing new comes in.
    pub fn trim_at(&mut self, now: Timestamp) {
        let cutoff = now.saturating_sub(self.window);

        if let Some(segment) = self.segment.as_mut() {
            let video = &mut segment.video;
            video.drop_groups_before(cutoff);
            let stale = video.last().is_some_and(|p| p.end() <= cutoff);
            let endless_group =
                video.group_count() == 1 && video.span() > self.window * MAX_GROUP_WINDOWS;
            if stale || endless_group {
                video.clear();
                segment.waiting_for_keyframe = true;
            }
        }

        let audio_limit = self
            .segment
            .as_ref()
            .and_then(|s| s.video.front())
            .map_or(cutoff, |p| p.pts);
        for track in &mut self.audio {
            track.drop_ended_by(audio_limit);
        }
    }
}

#[cfg(test)]
mod tests;
