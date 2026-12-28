mod audio;
mod clock;
mod state;
mod tempo;
mod video;

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rewind_core::platform::{AudioFeed, AudioOutput};
use rsmpeg::avutil::AVHWDeviceContext;
use rsmpeg::error::RsmpegError;

pub use audio::SoundTrack;
pub use state::Status;
pub use video::VideoFrame;

use audio::AudioReader;
use state::{State, Target};
use tempo::Tempo;
use video::VideoReader;

/// Pictures this close in time are the same one, in seconds.
const SAME_PICTURE: f64 = 0.0005;

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("cannot read the clip: {0}")]
    Io(#[from] io::Error),
    #[error("the clip has no video")]
    NoVideo,
    #[error("FFmpeg has no {0}")]
    Missing(&'static str),
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

/// Plays one clip at a time. Every call returns at once; decoding happens on its own threads
/// and `redraw` is called when there is something new to show.
pub struct Player {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    redraw: Box<dyn Fn() + Send + Sync>,
    output: Mutex<Option<Box<dyn AudioOutput>>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_output(&self) -> MutexGuard<'_, Option<Box<dyn AudioOutput>>> {
        self.output.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn wake_output(&self) {
        if let Some(output) = self.lock_output().as_ref() {
            output.wake();
        }
    }
}

impl Player {
    /// # Safety
    ///
    /// On Windows, `device` must be a reference, given to the player, to a multithread-protected
    /// `ID3D11Device`.
    pub unsafe fn start(
        device: *mut c_void,
        redraw: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, PlayerError> {
        let device = crate::encoder::d3d11::device_context(device)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                volumes: [1.0; SoundTrack::COUNT],
                ..State::default()
            }),
            changed: Condvar::new(),
            redraw,
            output: Mutex::new(None),
        });
        let mut player = Self {
            shared: shared.clone(),
            threads: Vec::new(),
        };
        let device = SendDevice(device);
        player.spawn("player-video", {
            let shared = shared.clone();
            move || {
                let device = device;
                run_video(&shared, &device.0);
            }
        })?;
        player.spawn("player-sound", move || run_sound(&shared))?;
        Ok(player)
    }

    fn spawn(&mut self, name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
        let thread = thread::Builder::new().name(name.to_owned()).spawn(run)?;
        self.threads.push(thread);
        Ok(())
    }

    /// The sound of the player, for the speakers.
    pub fn feed(&self) -> Box<dyn AudioFeed> {
        Box::new(Feed(self.shared.clone()))
    }

    pub fn set_output(&self, output: Box<dyn AudioOutput>) {
        *self.shared.lock_output() = Some(output);
    }

    fn change<T>(&self, change: impl FnOnce(&mut State, Instant) -> T) -> T {
        let result = change(&mut self.shared.lock(), Instant::now());
        self.shared.changed.notify_all();
        self.shared.wake_output();
        (self.shared.redraw)();
        result
    }

    /// Opens a clip at its start and plays it when `play` says so.
    pub fn open(&self, clip: &Path, play: bool) {
        self.change(|state, now| {
            state.open(Some(clip.to_path_buf()), now);
            state.playing = play;
        });
    }

    pub fn close(&self) {
        self.change(|state, now| {
            state.open(None, now);
            state.playing = false;
        });
    }

    pub fn play(&self) {
        self.change(State::play);
    }

    pub fn pause(&self) {
        self.change(State::pause);
    }

    /// Goes to the picture at `at` seconds.
    pub fn seek(&self, at: f64) {
        self.change(|state, now| state.seek(Target::At(at), now));
    }

    /// Goes to `at` seconds while the user is still looking for a place, so a picture that is
    /// close shows first. Nothing plays until the next [`seek`](Self::seek).
    pub fn scrub(&self, at: f64) {
        self.change(|state, now| {
            state.seek(Target::Near(at), now);
            state.scrubbing = true;
        });
    }

    /// Pauses and shows the next picture.
    pub fn step_forward(&self) {
        self.change(|state, now| {
            if !state.holding {
                state.step(now);
            }
        });
    }

    /// Pauses and shows the picture before this one.
    pub fn step_back(&self) {
        self.change(|state, now| {
            if !state.holding {
                state.pause(now);
                if state.range.is_none_or(|(start, _)| state.shown > start) {
                    state.seek(Target::Before(state.shown), now);
                }
            }
        });
    }

    /// Keeps to a part of the clip, which plays over and over, until the next clip or `None`.
    pub fn set_range(&self, range: Option<(f64, f64)>) {
        self.change(|state, _| state.range = range);
    }

    pub fn set_speed(&self, speed: f64) {
        self.change(|state, now| state.set_speed(speed, now));
    }

    pub fn set_volume(&self, track: SoundTrack, volume: f32) {
        self.shared.lock().volumes[track as usize] = volume.clamp(0.0, 1.0);
    }

    /// The picture to show now, when it is another one than the last time.
    pub fn frame(&self) -> Option<VideoFrame> {
        let (frame, elsewhere) = {
            let mut state = self.shared.lock();
            let serial = state.video_serial;
            let frame = state.frame(Instant::now());
            (frame, state.video_serial != serial)
        };
        if frame.is_some() || elsewhere {
            self.shared.changed.notify_all();
        }
        frame
    }

    /// How long the window can wait before it draws again; `None` while nothing moves.
    pub fn next_draw(&self) -> Option<Duration> {
        self.shared.lock().next_draw(Instant::now())
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status(Instant::now())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.open(None, Instant::now());
            state.quit = true;
        }
        self.shared.changed.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        // Its thread holds the feed, and with that everything shared.
        let output = self.shared.lock_output().take();
        drop(output);
    }
}

struct SendDevice(AVHWDeviceContext);

// Reference-counted, for a device that takes calls from any thread.
unsafe impl Send for SendDevice {}

struct Feed(Arc<Shared>);

impl AudioFeed for Feed {
    fn fill(&mut self, out: &mut [f32], audible_in: Duration) -> bool {
        let plays = self.0.lock().fill(out, audible_in, Instant::now());
        if plays {
            self.0.changed.notify_all();
        }
        plays
    }
}

enum VideoWork {
    Open(Option<PathBuf>),
    Seek(Target),
    Next,
}

fn run_video(shared: &Shared, device: &AVHWDeviceContext) {
    let mut reader: Option<VideoReader> = None;
    loop {
        let (work, serial) = {
            let mut state = shared.lock();
            loop {
                if state.quit {
                    return;
                }
                if let Some(clip) = state.open_video.take() {
                    break (VideoWork::Open(clip), state.video_serial);
                }
                let open = reader.as_ref();
                if open.is_some()
                    && let Some(target) = state.target.take()
                {
                    break (VideoWork::Seek(target), state.video_serial);
                }
                if open.is_some_and(|reader| !reader.ended()) && state.room_for_frames() {
                    break (VideoWork::Next, state.video_serial);
                }
                state = shared.wait(state);
            }
        };
        match work {
            VideoWork::Open(clip) => {
                reader = None;
                let Some(clip) = clip else { continue };
                match VideoReader::open(&clip, device) {
                    Ok((opened, first)) => {
                        {
                            let mut state = shared.lock();
                            if state.open_video.is_some() {
                                continue;
                            }
                            state.duration = opened.duration().max(first.time);
                            state.aspect = opened.aspect();
                        }
                        reader = Some(opened);
                        push(shared, serial, vec![first], None);
                    }
                    Err(error) => {
                        tracing::warn!(clip = %clip.display(), "cannot play the clip: {error}");
                        fail(shared);
                    }
                }
            }
            VideoWork::Seek(target) => {
                let Some(open) = &mut reader else { continue };
                if let Err(error) = go_to(shared, open, target, serial) {
                    tracing::warn!("cannot go to that part of the clip: {error}");
                    fail(shared);
                    reader = None;
                }
            }
            VideoWork::Next => {
                let Some(open) = &mut reader else { continue };
                match open.next() {
                    Ok(Some(frame)) => {
                        push(shared, serial, vec![frame], None);
                    }
                    Ok(None) => no_more(shared, serial),
                    Err(error) => {
                        tracing::warn!("cannot play on: {error}");
                        fail(shared);
                        reader = None;
                    }
                }
            }
        }
    }
}

fn fail(shared: &Shared) {
    {
        let mut state = shared.lock();
        if state.open_video.is_some() {
            return;
        }
        state.pause(Instant::now());
        state.failed = true;
    }
    (shared.redraw)();
}

/// Hands pictures over unless others are wanted by now. `moment` moves the clock.
fn push(shared: &Shared, serial: u64, frames: Vec<VideoFrame>, moment: Option<f64>) {
    let show = {
        let now = Instant::now();
        let mut state = shared.lock();
        if state.video_serial != serial {
            return;
        }
        if let Some(moment) = moment {
            state.clock.set(moment, now);
        }
        state.frames.extend(frames);
        if state.holding {
            state.stop_holding(now);
        }
        state.show_next || !state.clock.running()
    };
    if show {
        shared.changed.notify_all();
        shared.wake_output();
        (shared.redraw)();
    }
}

fn no_more(shared: &Shared, serial: u64) {
    let mut state = shared.lock();
    if state.video_serial == serial {
        state.ended = true;
    }
}

/// Decodes from the keyframe before the target up to it. Stops when another picture is wanted.
fn go_to(
    shared: &Shared,
    reader: &mut VideoReader,
    target: Target,
    serial: u64,
) -> Result<(), PlayerError> {
    let (at, back, mut early) = match target {
        Target::At(at) => (at, false, false),
        Target::Near(at) => (at, false, true),
        Target::Before(at) => (at - 2.0 * SAME_PICTURE, true, false),
    };
    reader.seek(at)?;
    let mut last = None;
    let mut next = None;
    while let Some(frame) = reader.next()? {
        if shared.lock().video_serial != serial {
            return Ok(());
        }
        if frame.time > at + SAME_PICTURE {
            next = Some(frame);
            break;
        }
        if std::mem::take(&mut early) {
            push(shared, serial, vec![frame], None);
        } else {
            last = Some(frame);
        }
    }
    let frames: Vec<VideoFrame> = last.into_iter().chain(next).collect();
    let moment = frames.first().filter(|_| back).map(|frame| frame.time);
    if reader.ended() {
        no_more(shared, serial);
    }
    push(shared, serial, frames, moment);
    Ok(())
}

enum SoundWork {
    Open(Option<PathBuf>),
    Start(f64, f64),
    Next,
}

fn run_sound(shared: &Shared) {
    let mut reader: Option<AudioReader> = None;
    let mut tempo = Tempo::new(1.0, 1);
    let mut playing = false;
    loop {
        let (work, serial) = {
            let mut state = shared.lock();
            loop {
                if state.quit {
                    return;
                }
                if let Some(clip) = state.open_sound.take() {
                    break (SoundWork::Open(clip), state.sound_serial);
                }
                if reader.is_some() {
                    if let Some(from) = state.sound_from.take() {
                        let work = SoundWork::Start(from, state.clock.speed());
                        break (work, state.sound_serial);
                    }
                    if playing && state.clock.running() && state.room_for_sound() {
                        break (SoundWork::Next, state.sound_serial);
                    }
                }
                state = shared.wait(state);
            }
        };
        match work {
            SoundWork::Open(clip) => {
                playing = false;
                reader = clip.and_then(|clip| {
                    AudioReader::open(&clip)
                        .inspect_err(|error| tracing::debug!("no sound for the clip: {error}"))
                        .ok()
                        .flatten()
                });
                {
                    let mut state = shared.lock();
                    if state.open_sound.is_some() {
                        continue;
                    }
                    state.sound.parts = reader.as_ref().map_or_else(Vec::new, AudioReader::parts);
                }
                (shared.redraw)();
            }
            SoundWork::Start(from, speed) => {
                let Some(open) = &mut reader else { continue };
                tempo = Tempo::new(speed, open.channels());
                playing = open
                    .seek(from)
                    .inspect_err(|error| tracing::debug!("no sound from there: {error}"))
                    .is_ok();
                let mut state = shared.lock();
                if state.sound_serial == serial {
                    state.sound.at = from;
                }
            }
            SoundWork::Next => {
                let Some(open) = &mut reader else { continue };
                match open.next() {
                    Ok(Some(samples)) => {
                        let mut ready = Vec::new();
                        tempo.push(&samples, &mut ready);
                        let mut state = shared.lock();
                        if state.sound_serial == serial {
                            state.sound.samples.extend(ready);
                        }
                    }
                    Ok(None) => playing = false,
                    Err(error) => {
                        tracing::warn!("the sound stops here: {error}");
                        playing = false;
                    }
                }
            }
        }
    }
}

// The build server has no graphics card and leaves these out.
#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod tests;
