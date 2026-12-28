use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::audio::{CHANNELS, MAX_PARTS, Part, RATE, SoundTrack};
use super::clock::{Clock, TOLERANCE};
use super::video::VideoFrame;

/// Pictures decoded ahead, so a slow one does not show.
const FRAMES_AHEAD: usize = 4;
/// Sound decoded ahead, in seconds.
const SOUND_AHEAD: f64 = 0.4;
/// When the pictures are this far behind, the player skips ahead instead of racing after them.
const TOO_LATE: f64 = 0.5;
const SKIP_AHEAD: f64 = 0.15;
/// Volume changes and starts take this many samples, so they do not click.
const RAMP: f32 = 480.0;
/// The time moves on at least this often, also between pictures that are far apart.
const LONGEST_WAIT: f64 = 0.05;
/// How soon to look again when the next picture is not decoded yet.
const RETRY: f64 = 0.005;

/// Which picture to go to, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Target {
    /// The picture at this moment.
    At(f64),
    /// The same, but the nearest picture that is quick to get shows first.
    Near(f64),
    /// The last picture before this one.
    Before(f64),
}

/// What the player shows and does now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    pub position: f64,
    pub duration: f64,
    /// Width divided by height, zero until the clip is open.
    pub aspect: f32,
    pub playing: bool,
    /// Which sounds the clip has, by [`SoundTrack`].
    pub sounds: [bool; SoundTrack::COUNT],
    pub failed: bool,
}

/// Everything the threads of the player share.
#[derive(Default)]
pub(super) struct State {
    pub quit: bool,
    pub open_video: Option<Option<PathBuf>>,
    pub open_sound: Option<Option<PathBuf>>,
    pub target: Option<Target>,
    /// Where the sound has to start again, at the speed of the clock.
    pub sound_from: Option<f64>,
    /// Goes up when what is being decoded is no longer wanted.
    pub video_serial: u64,
    pub sound_serial: u64,
    pub frames: VecDeque<VideoFrame>,
    /// No pictures come after the ones in `frames`.
    pub ended: bool,
    /// The next picture shows whatever the clock says.
    pub show_next: bool,
    pub clock: Clock,
    pub playing: bool,
    /// The user is still looking for a place, so nothing plays.
    pub scrubbing: bool,
    /// The clock waits for the first picture.
    pub holding: bool,
    /// When the picture that shows now belongs.
    pub shown: f64,
    pub duration: f64,
    /// The part that plays over and over, from its start to its end.
    pub range: Option<(f64, f64)>,
    pub aspect: f32,
    pub failed: bool,
    pub sound: Sound,
    pub volumes: [f32; SoundTrack::COUNT],
}

/// Decoded sound that waits to be heard, already at the right speed.
#[derive(Default)]
pub(super) struct Sound {
    /// When the first sample belongs, in seconds of the clip.
    pub at: f64,
    /// The tracks that lie side by side in the samples.
    pub parts: Vec<Part>,
    pub samples: VecDeque<f32>,
    /// The volumes that were last heard; they move to the wanted ones step by step.
    levels: [f32; MAX_PARTS],
}

impl Sound {
    pub fn clear(&mut self) {
        self.samples.clear();
        self.levels = [0.0; MAX_PARTS];
    }

    fn channels(&self) -> usize {
        self.parts.len() * CHANNELS
    }

    fn has(&self, track: SoundTrack) -> bool {
        self.parts.contains(&Some(track))
    }

    /// How loud each track has to be. Windows leaves tiny gaps when it records programs apart,
    /// so the mix plays as long as all sounds are equally loud.
    fn wanted(&self, volumes: &[f32; SoundTrack::COUNT]) -> [f32; MAX_PARTS] {
        let mut sounds = self.parts.iter().flatten().map(|t| volumes[*t as usize]);
        let first = sounds.next().unwrap_or(0.0);
        let mixed = self.parts.contains(&None) && sounds.all(|volume| volume == first);
        std::array::from_fn(|place| match self.parts.get(place) {
            Some(None) if mixed => first,
            Some(Some(track)) if !mixed => volumes[*track as usize],
            _ => 0.0,
        })
    }

    fn length(&self) -> usize {
        self.samples.len() / self.channels().max(1)
    }

    fn drop_first(&mut self, samples: usize, speed: f64) {
        let count = samples.min(self.length());
        self.samples.drain(..count * self.channels());
        self.at += count as f64 / RATE * speed;
    }
}

impl State {
    pub fn open(&mut self, clip: Option<PathBuf>, now: Instant) {
        self.open_video = Some(clip.clone());
        self.open_sound = Some(clip);
        self.target = None;
        self.scrubbing = false;
        self.clear_frames();
        self.stop_sound();
        self.clock.stop(now);
        self.clock.set(0.0, now);
        self.holding = true;
        self.duration = 0.0;
        self.range = None;
        self.aspect = 0.0;
        self.sound.parts.clear();
        self.failed = false;
        self.shown = 0.0;
    }

    pub fn seek(&mut self, target: Target, now: Instant) {
        let (Target::At(at) | Target::Near(at) | Target::Before(at)) = target;
        self.target = Some(target);
        self.scrubbing = false;
        self.clear_frames();
        self.stop_sound();
        self.clock.stop(now);
        self.clock.set(at.clamp(0.0, self.duration), now);
        self.holding = true;
    }

    fn clear_frames(&mut self) {
        self.video_serial += 1;
        self.frames.clear();
        self.ended = false;
        self.show_next = true;
    }

    fn stop_sound(&mut self) {
        self.sound_serial += 1;
        self.sound_from = None;
        self.sound.clear();
    }

    pub fn room_for_frames(&self) -> bool {
        self.frames.len() < FRAMES_AHEAD
    }

    pub fn room_for_sound(&self) -> bool {
        (self.sound.length() as f64) < SOUND_AHEAD * RATE
    }

    /// Lets the clock and the sound go once the first picture after opening or seeking is there,
    /// or turns out not to exist.
    pub fn stop_holding(&mut self, now: Instant) {
        self.holding = false;
        if self.playing && !self.scrubbing {
            self.start(now);
        }
    }

    pub fn play(&mut self, now: Instant) {
        self.playing = true;
        if self.at_end(now) && !self.holding {
            self.seek(Target::At(self.beginning()), now);
        } else if !self.holding && !self.clock.running() {
            self.start(now);
        }
    }

    pub fn pause(&mut self, now: Instant) {
        self.playing = false;
        self.clock.stop(now);
        self.stop_sound();
    }

    fn start(&mut self, now: Instant) {
        self.clock.run(now);
        self.restart_sound(now);
    }

    pub fn set_speed(&mut self, speed: f64, now: Instant) {
        self.clock.set_speed(speed, now);
        if self.clock.running() {
            self.restart_sound(now);
        }
    }

    fn restart_sound(&mut self, now: Instant) {
        self.stop_sound();
        self.sound_from = Some(self.clock.at(now));
    }

    fn at_end(&self, now: Instant) -> bool {
        self.duration > 0.0 && self.clock.at(now) >= self.end()
    }

    fn beginning(&self) -> f64 {
        self.range.map_or(0.0, |(start, _)| start)
    }

    fn end(&self) -> f64 {
        self.range
            .map_or(self.duration, |(_, end)| end.min(self.duration))
    }

    /// The picture for this moment when it is another one than before.
    pub fn frame(&mut self, now: Instant) -> Option<VideoFrame> {
        if self.at_end(now) && self.clock.running() && self.range.is_some() {
            self.seek(Target::At(self.beginning()), now);
        } else if self.at_end(now) && self.clock.running() {
            self.pause(now);
            self.clock.set(self.duration, now);
        }
        let at = self.clock.at(now);
        let due = self.frames.iter().rposition(|frame| frame.time <= at);
        let due = due.or_else(|| (self.show_next && !self.frames.is_empty()).then_some(0));
        let frame = self.frames.drain(..=due?).next_back()?;
        self.show_next = false;
        self.shown = frame.time;
        if self.clock.running()
            && self.target.is_none()
            && at - frame.time > TOO_LATE
            && self.frames.is_empty()
            && at + SKIP_AHEAD < self.end()
        {
            self.clear_frames();
            self.target = Some(Target::At(at + SKIP_AHEAD));
        }
        Some(frame)
    }

    /// How long the window can wait before it draws again; `None` while nothing moves.
    pub fn next_draw(&self, now: Instant) -> Option<Duration> {
        if !self.clock.running() {
            return None;
        }
        let wait = match self.frames.front() {
            Some(next) => (next.time - self.clock.at(now)) / self.clock.speed(),
            None if self.ended => LONGEST_WAIT,
            None => RETRY,
        };
        Some(Duration::from_secs_f64(wait.clamp(0.0, LONGEST_WAIT)))
    }

    /// Pauses and goes one picture on, unless that is not decoded yet.
    pub fn step(&mut self, now: Instant) {
        self.pause(now);
        if let Some(next) = self.frames.front()
            && self.range.is_none_or(|(_, end)| next.time < end)
        {
            self.clock.set(next.time, now);
        }
    }

    pub fn status(&self, now: Instant) -> Status {
        Status {
            position: self.clock.at(now).min(self.duration),
            duration: self.duration,
            aspect: self.aspect,
            playing: self.playing,
            sounds: [SoundTrack::Game, SoundTrack::Other, SoundTrack::Microphone]
                .map(|track| self.sound.has(track)),
            failed: self.failed,
        }
    }

    /// Fills `out` with what is heard from `audible_in` on; false when nothing plays.
    pub fn fill(&mut self, out: &mut [f32], audible_in: Duration, now: Instant) -> bool {
        out.fill(0.0);
        if !self.clock.running() || self.at_end(now) {
            return false;
        }
        let mut out = out;
        let speed = self.clock.speed();
        let ahead = self.sound.at - self.clock.after(now, audible_in);
        if self.sound.length() == 0 {
            return true;
        }
        if ahead < -TOLERANCE {
            self.sound
                .drop_first((-ahead / speed * RATE) as usize, speed);
        } else if ahead > TOLERANCE {
            let silence = (ahead / speed * RATE) as usize * CHANNELS;
            let from = silence.min(out.len());
            out = &mut out[from..];
        } else {
            self.clock.give_way(ahead);
        }
        let count = (out.len() / CHANNELS).min(self.sound.length());
        self.mix(&mut out[..count * CHANNELS]);
        self.sound.drop_first(count, speed);
        true
    }

    fn mix(&mut self, out: &mut [f32]) {
        let width = self.sound.channels();
        let wanted = self.sound.wanted(&self.volumes);
        let step = 1.0 / RAMP;
        for (index, sample) in out.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
            for track in 0..width / CHANNELS {
                let level = &mut self.sound.levels[track];
                *level += (wanted[track] - *level).clamp(-step, step);
                for (channel, value) in sample.iter_mut().enumerate() {
                    *value +=
                        self.sound.samples[index * width + track * CHANNELS + channel] * *level;
                }
            }
            for value in sample {
                *value = crate::audio::limit(*value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SoundTrack::{Game, Microphone, Other};

    fn wanted(parts: &[Part], volumes: [f32; 3]) -> Vec<f32> {
        let sound = Sound {
            parts: parts.to_vec(),
            ..Sound::default()
        };
        sound.wanted(&volumes)[..parts.len()].to_vec()
    }

    #[test]
    fn the_mix_plays_until_one_sound_differs() {
        let all = [None, Some(Game), Some(Other), Some(Microphone)];
        assert_eq!(wanted(&all, [1.0, 1.0, 1.0]), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(wanted(&all, [0.4, 0.4, 0.4]), [0.4, 0.0, 0.0, 0.0]);
        assert_eq!(wanted(&all, [0.0, 1.0, 0.5]), [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn only_sounds_that_the_clip_has_count() {
        let split = [None, Some(Game), Some(Other)];
        assert_eq!(wanted(&split, [1.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
        assert_eq!(wanted(&[Some(Game)], [0.7, 0.0, 0.0]), [0.7]);
        assert!(wanted(&[], [1.0, 1.0, 1.0]).is_empty());
    }
}
