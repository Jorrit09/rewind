use crate::shrinker::Shrinker;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rewind_core::audio::{AudioFormat, MICROPHONE_TRACK, TRACK_COUNT};
use rewind_core::banner::BannerMessage;
use rewind_core::buffer::{AudioPacket, ReplayBuffer, VideoPacket};
use rewind_core::config::Config;
use rewind_core::games::{FocusHistory, FocusedGame};
use rewind_core::naming::clip_place;
use rewind_core::paths;
use rewind_core::platform::{GpuSurface, GpuVendor, MonitorId, WindowId};
use rewind_core::status::RecorderStatus;
use rewind_core::thumbnail::Thumbnails;
use rewind_core::time::Timestamp;
use rewind_media::{
    EncoderSettings, PictureError, SaveRequest, Saved, Saver, VideoEncoder, VideoFormat,
    make_thumbnails, open_encoder, save_icon,
};
use rewind_platform_windows::{
    BannerPoster, GpuFrame, TrayPoster, exe_icon, local_time, now, window_exists,
};

use crate::screen::Screen;
use crate::sound::Sounds;
use crate::stats::Stats;

const RETRY_AFTER: Duration = Duration::from_secs(3);
const CHECK_SCREEN_EVERY: Duration = Duration::from_secs(2);

pub enum Input {
    Frame(GpuFrame, Timestamp, u64),
    Resized(u64),
    CaptureEnded(u64, String),
    Audio(usize, AudioPacket),
    Save,
    SetPaused(bool),
    Resumed,
    ScreensChanged,
    Focus(Option<FocusedGame>, Timestamp),
    Notice(BannerMessage),
    Reload(Box<Config>),
    Stop(Option<String>),
}

pub enum Ended {
    Stopped(Option<String>),
    Reload { config: Box<Config>, paused: bool },
}

pub struct Settings {
    pub vendor: GpuVendor,
    pub encoder: EncoderSettings,
    pub window: Duration,
    pub microphone: bool,
    pub output_dir: PathBuf,
    pub start_paused: bool,
    pub warn_admin_games: bool,
    pub run_as_admin: bool,
    pub shrinker: Option<Shrinker>,
}

/// Where the user hears from the recording.
#[derive(Default)]
pub struct Posters {
    pub banner: Option<BannerPoster>,
    pub tray: Option<TrayPoster>,
}

/// What was recorded last. It stays while recording starts again with new settings.
pub struct Recorded {
    buffer: ReplayBuffer<Arc<VideoFormat>>,
    focus: FocusHistory,
}

impl Recorded {
    pub fn new() -> Self {
        Self {
            buffer: ReplayBuffer::new(Duration::ZERO, TRACK_COUNT),
            focus: FocusHistory::new(Duration::ZERO),
        }
    }

    fn follow(&mut self, settings: &Settings) {
        self.buffer.set_window(settings.window);
        self.focus.set_keep(settings.window);
        // Who turns the microphone off does not expect to be heard in the next clip.
        if !settings.microphone {
            self.buffer.clear_audio(MICROPHONE_TRACK);
        }
    }
}

pub fn run(
    inputs: &Receiver<Input>,
    settings: &Settings,
    recorded: &mut Recorded,
    screen: &mut Screen,
    saver: &Saver,
    posters: Posters,
    sounds: &mut Sounds,
) -> Ended {
    let mut run = Run {
        pipeline: Pipeline::new(settings, recorded, posters),
        screen,
        saver,
        sounds,
        game_screen: None,
    };
    if settings.start_paused {
        run.set_paused(true);
    }
    run.report_status();
    let mut next_check = Instant::now() + CHECK_SCREEN_EVERY;
    loop {
        let wait = next_check.saturating_duration_since(Instant::now());
        let input = match inputs.recv_timeout(wait) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ended::Stopped(None),
        };
        if Instant::now() >= next_check {
            next_check = Instant::now() + CHECK_SCREEN_EVERY;
            run.check();
        }
        let Some(input) = input else {
            run.report_status();
            continue;
        };
        if let Some(ended) = run.handle(input) {
            return ended;
        }
        run.report_status();
        run.pipeline.report_stats();
    }
}

/// One stretch of recording with the same settings.
struct Run<'a> {
    pipeline: Pipeline<'a>,
    screen: &'a mut Screen,
    saver: &'a Saver,
    sounds: &'a mut Sounds,
    /// The window of the last game and the monitor it was on.
    game_screen: Option<(WindowId, MonitorId)>,
}

impl Run<'_> {
    fn check(&mut self) {
        self.sounds.game.stop_when_closed();
        let game_closed = self
            .game_screen
            .take_if(|(window, _)| !window_exists(*window))
            .is_some();
        if game_closed || self.screen.needs_check() {
            self.follow();
        }
        if self.pipeline.encoder.is_none() || !self.screen.is_running() {
            self.pipeline.recorded.buffer.trim_at(now());
        }
    }

    fn handle(&mut self, input: Input) -> Option<Ended> {
        let paused = self.pipeline.paused;
        match input {
            Input::Frame(frame, time, session) if !paused && session == self.screen.session() => {
                self.pipeline.encode(frame, time);
            }
            Input::Resized(session) if session == self.screen.session() => {
                self.pipeline.close_encoder();
            }
            Input::Frame(..) | Input::Resized(_) => {}
            Input::CaptureEnded(session, reason) => self.screen.ended(session, &reason),
            Input::Audio(track, packet) if !paused => self.pipeline.push_audio(track, packet),
            Input::Audio(..) => {}
            Input::Save if paused => self.pipeline.notify(BannerMessage::paused()),
            Input::Save => self.pipeline.save(self.saver),
            Input::SetPaused(wanted) if wanted == paused => {}
            Input::SetPaused(wanted) => self.set_paused(wanted),
            Input::Resumed => {
                self.screen
                    .ended(self.screen.session(), "resumed from sleep");
                self.follow();
            }
            Input::ScreensChanged => self.follow(),
            Input::Focus(focused, at) => self.focus(focused, at),
            Input::Notice(message) => self.pipeline.notify(message),
            Input::Reload(config) => {
                self.pipeline.close_encoder();
                self.pipeline.recorded.focus.focus(None, now());
                return Some(Ended::Reload { config, paused });
            }
            Input::Stop(reason) => return Some(Ended::Stopped(reason)),
        }
        None
    }

    fn focus(&mut self, focused: Option<FocusedGame>, at: Timestamp) {
        if let Some(focused) = &focused {
            self.pipeline.warn_if_admin(focused);
            self.sounds.game.follow(focused);
            if !self.pipeline.paused {
                self.sounds.game.start();
            }
        }
        let (game, monitor) = focused.map_or((None, None), |f| {
            (Some(f.game), f.monitor.map(|monitor| (f.window, monitor)))
        });
        self.pipeline.recorded.focus.focus(game, at);
        if monitor.is_some() {
            self.game_screen = monitor;
            self.follow();
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if paused {
            self.sounds.stop();
            self.pipeline.pause(self.screen);
        } else {
            tracing::info!("recording resumed");
            self.pipeline.paused = false;
            self.sounds.start();
            self.follow();
        }
    }

    /// Records the monitor that should be recorded now.
    fn follow(&mut self) {
        if !self.pipeline.paused {
            let game = self.game_screen.as_ref().map(|(_, monitor)| monitor);
            self.pipeline.follow(self.screen, game);
        }
    }

    fn report_status(&mut self) {
        self.pipeline.report_status(self.screen);
    }
}

struct Pipeline<'a> {
    settings: &'a Settings,
    recorded: &'a mut Recorded,
    posters: Posters,
    paused: bool,
    reported: Option<RecorderStatus>,
    encoder_settings: EncoderSettings,
    encoder: Option<Box<dyn VideoEncoder>>,
    retry_at: Option<Timestamp>,
    packets: Vec<VideoPacket>,
    stats: Stats,
    warned_admin_games: HashSet<PathBuf>,
}

impl<'a> Pipeline<'a> {
    fn new(settings: &'a Settings, recorded: &'a mut Recorded, posters: Posters) -> Self {
        recorded.follow(settings);
        Self {
            settings,
            recorded,
            posters,
            paused: false,
            reported: None,
            encoder_settings: settings.encoder,
            encoder: None,
            retry_at: None,
            packets: Vec::new(),
            stats: Stats::new(),
            warned_admin_games: HashSet::new(),
        }
    }

    fn report_stats(&mut self) {
        self.stats
            .report_if_due(self.recorded.buffer.memory_bytes());
    }

    fn warn_if_admin(&mut self, focused: &FocusedGame) {
        if self.settings.warn_admin_games
            && focused.runs_as_admin
            && self.warned_admin_games.insert(focused.game.exe.clone())
        {
            tracing::info!(game = %focused.game.name, "the game runs as administrator");
            self.notify(BannerMessage::game_runs_as_admin(
                &focused.game.name,
                self.settings.run_as_admin,
            ));
        }
    }

    fn follow(&mut self, screen: &mut Screen, game: Option<&MonitorId>) {
        match screen.follow(game) {
            Ok(Some(fps)) => {
                self.close_encoder();
                self.encoder_settings.fps = fps;
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("cannot capture the monitor: {error}"),
        }
    }

    fn pause(&mut self, screen: &mut Screen) {
        tracing::info!("recording paused");
        self.paused = true;
        screen.stop();
        self.close_encoder();
        self.recorded.buffer.clear();
    }

    fn report_status(&mut self, screen: &Screen) {
        if let Some(tray) = &self.posters.tray {
            tray.set_monitor(screen.recorded());
        }
        let status = RecorderStatus::of(self.paused, screen.is_running(), self.retry_at.is_some());
        if self.reported == Some(status) {
            return;
        }
        self.reported = Some(status);
        tracing::info!(?status, "recorder status");
        if let Some(tray) = &self.posters.tray {
            tray.set_status(status);
        }
    }

    fn encode(&mut self, frame: GpuFrame, time: Timestamp) {
        let size = (frame.width(), frame.height());
        if self
            .encoder
            .as_ref()
            .is_some_and(|e| (e.format().width, e.format().height) != size)
        {
            self.close_encoder();
        }
        self.ensure_encoder(&frame, time);
        let Some(encoder) = self.encoder.as_mut() else {
            return;
        };
        let started = Instant::now();
        let encoded = encoder.encode(Box::new(frame), time, &mut self.packets);
        self.stats.frame(started.elapsed());
        if let Err(error) = encoded {
            tracing::error!("encoding failed, restarting the encoder: {error}");
            self.fail(time);
        }
        self.flush_packets();
    }

    fn ensure_encoder(&mut self, frame: &GpuFrame, time: Timestamp) {
        if self.encoder.is_some() || self.retry_at.is_some_and(|at| time < at) {
            return;
        }
        match open_encoder(self.settings.vendor, frame, self.encoder_settings) {
            Ok(encoder) => {
                self.recorded.buffer.start_segment(encoder.format().clone());
                self.encoder = Some(encoder);
                self.retry_at = None;
            }
            Err(error) => {
                tracing::error!("cannot start the encoder: {error}");
                self.fail(time);
            }
        }
    }

    fn fail(&mut self, time: Timestamp) {
        self.encoder = None;
        self.retry_at = Some(time.saturating_add(RETRY_AFTER));
    }

    fn close_encoder(&mut self) {
        if let Some(mut encoder) = self.encoder.take()
            && let Err(error) = encoder.finish(&mut self.packets)
        {
            tracing::warn!("cannot finish the encoder: {error}");
        }
        self.flush_packets();
        self.retry_at = None;
    }

    fn flush_packets(&mut self) {
        for packet in self.packets.drain(..) {
            if let Err(error) = self.recorded.buffer.push_video(packet) {
                tracing::warn!("video dropped until the next keyframe: {error}");
            }
        }
    }

    fn push_audio(&mut self, track: usize, packet: AudioPacket) {
        if let Err(error) = self.recorded.buffer.push_audio(track, packet) {
            tracing::debug!(track, "audio packet dropped: {error}");
        }
    }

    fn save(&self, saver: &Saver) {
        let Some(clip) = self.recorded.buffer.snapshot() else {
            tracing::warn!("nothing recorded yet, no clip saved");
            self.notify(BannerMessage::nothing_recorded());
            return;
        };
        let main_game = clip
            .start()
            .and_then(|start| self.recorded.focus.main_game(start, now()));
        let game = main_game.map(|g| g.name.clone());
        let exe = main_game.map(|g| g.exe.clone());
        let length = clip.duration();
        let (folder, stem) = clip_place(game.as_deref(), local_time());
        tracing::info!(
            seconds = length.as_secs_f32(),
            game = game.as_deref().unwrap_or_default(),
            "saving clip"
        );
        self.notify(BannerMessage::saved(game.as_deref(), length));
        let banner = self.posters.banner.clone();
        let shrinker = self.settings.shrinker.clone();
        let rescue_dirs = paths::rescue_dirs();
        let rescue_dirs = rescue_dirs.iter().map(|dir| dir.join(&folder)).collect();
        saver.save(
            SaveRequest {
                clip,
                audio_format: AudioFormat::STANDARD,
                dir: self.settings.output_dir.join(folder),
                rescue_dirs,
                stem,
            },
            Box::new(move |result| match result {
                Ok(Saved { path, rescued }) => {
                    tracing::info!(path = %path.display(), ?rescued, "clip saved");
                    if let (Some(failure), Some(banner)) = (rescued, banner) {
                        let dir = path.parent().and_then(Path::parent).unwrap_or(&path);
                        banner.show(BannerMessage::saved_elsewhere(failure, dir));
                    }
                    make_pictures(&path, exe.as_deref());
                    // The app moves a rescued clip, so shrinking it would only be in the way.
                    if let Some(shrinker) = shrinker.filter(|_| rescued.is_none()) {
                        shrinker.add(&path);
                    }
                }
                Err(error) => {
                    tracing::error!("{error}");
                    if let Some(banner) = banner {
                        banner.show(BannerMessage::failed(error.failure()));
                    }
                }
            }),
        );
    }

    fn notify(&self, message: BannerMessage) {
        if let Some(banner) = &self.posters.banner {
            banner.show(message);
        }
    }
}

/// Runs on the saver's background thread, after the banner already said the clip is saved.
fn make_pictures(clip: &Path, game_exe: Option<&Path>) {
    let made = std::panic::catch_unwind(|| {
        if let Some(exe) = game_exe
            && let Err(error) = keep_game_icon(exe, clip)
        {
            tracing::debug!(exe = %exe.display(), "cannot keep the game's icon: {error}");
        }
        Thumbnails::of_clip(&paths::thumbnails_dir(), clip)
            .map_err(PictureError::from)
            .and_then(|pictures| make_thumbnails(clip, &pictures))
    });
    match made {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(clip = %clip.display(), "cannot make the clip's pictures: {error}");
        }
        Err(_) => tracing::error!(clip = %clip.display(), "making the clip's pictures crashed"),
    }
}

fn keep_game_icon(exe: &Path, clip: &Path) -> Result<(), PictureError> {
    let Some(folder) = clip
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    else {
        return Ok(());
    };
    let file = paths::game_icon_file(folder);
    if file.exists() {
        return Ok(());
    }
    match exe_icon(exe, paths::GAME_ICON_SIZE) {
        Some(icon) => save_icon(&file, icon.width, icon.height, &icon.rgba),
        None => Ok(()),
    }
}

#[cfg(test)]
mod gpu_tests {
    use rewind_core::platform::GpuVendor;
    use rewind_platform_windows::encoder_gpu;

    use super::*;

    const FPS: u32 = 30;

    fn settings(vendor: GpuVendor, fps: u32) -> Settings {
        Settings {
            vendor,
            encoder: EncoderSettings {
                fps,
                ..EncoderSettings::default()
            },
            window: Duration::from_secs(45),
            microphone: true,
            output_dir: PathBuf::new(),
            start_paused: false,
            warn_admin_games: false,
            run_as_admin: false,
            shrinker: None,
        }
    }

    fn at(seconds: u32, frame: u32) -> Timestamp {
        Timestamp::from_ticks(1_000_000_000)
            .saturating_add(Duration::from_secs(seconds.into()))
            .saturating_add(Duration::from_secs(1) / FPS * frame)
    }

    fn encode(pipeline: &mut Pipeline, frame: &GpuFrame, seconds: std::ops::Range<u32>) {
        for second in seconds {
            for index in 0..FPS {
                pipeline.encode(frame.clone(), at(second, index));
            }
        }
    }

    #[test]
    fn a_failing_encoder_keeps_what_was_recorded() {
        let settings = settings(encoder_gpu().unwrap().vendor, FPS);
        let mut recorded = Recorded::new();
        let mut pipeline = Pipeline::new(&settings, &mut recorded, Posters::default());
        let first = GpuFrame::blank(1280, 720).unwrap();
        encode(&mut pipeline, &first, 0..5);
        // A texture of another device, such as after a driver restart, is an error.
        let other = GpuFrame::blank(1280, 720).unwrap();
        pipeline.encode(other.clone(), at(5, 0));
        assert!(pipeline.encoder.is_none() && pipeline.retry_at.is_some());
        encode(&mut pipeline, &other, 5..12);
        assert!(pipeline.encoder.is_some() && pipeline.retry_at.is_none());
        pipeline.close_encoder();

        let clip = recorded.buffer.snapshot().unwrap();
        assert_eq!(clip.first_frame(), Some(at(0, 0)));
        assert!(clip.duration() >= Duration::from_secs(11));
    }

    #[test]
    fn turning_the_microphone_off_forgets_what_it_heard() {
        let mut settings = settings(GpuVendor::Nvidia, FPS);
        let mut recorded = Recorded::new();
        recorded.follow(&settings);
        recorded.buffer.start_segment(Arc::new(VideoFormat {
            codec: rewind_media::VideoCodec::Av1,
            encoder: "test",
            width: 64,
            height: 64,
            ten_bit: false,
            extradata: Arc::from([]),
        }));
        let second = Duration::from_secs(1);
        let frame = VideoPacket {
            pts: at(0, 0),
            dts: at(0, 0),
            duration: second,
            keyframe: true,
            data: Arc::from([0]),
        };
        recorded.buffer.push_video(frame).unwrap();
        for track in 0..TRACK_COUNT {
            let sound = AudioPacket::audio(at(0, 0), second, Arc::from([0.5]));
            recorded.buffer.push_audio(track, sound).unwrap();
        }
        let heard = |recorded: &Recorded| {
            let clip = recorded.buffer.snapshot().unwrap();
            clip.audio.iter().map(Vec::len).collect::<Vec<_>>()
        };
        recorded.follow(&settings);
        assert_eq!(heard(&recorded), [1, 1, 1, 1]);
        settings.microphone = false;
        recorded.follow(&settings);
        assert_eq!(heard(&recorded), [1, 0, 1, 1]);
    }

    #[test]
    fn another_frame_rate_goes_on_with_the_clip() {
        let vendor = encoder_gpu().unwrap().vendor;
        let frame = GpuFrame::blank(1280, 720).unwrap();
        let mut recorded = Recorded::new();
        for (fps, seconds) in [(60, 0..4), (120, 4..8)] {
            let settings = settings(vendor, fps);
            let mut pipeline = Pipeline::new(&settings, &mut recorded, Posters::default());
            encode(&mut pipeline, &frame, seconds);
            pipeline.close_encoder();
        }
        let clip = recorded.buffer.snapshot().unwrap();
        assert_eq!(clip.first_frame(), Some(at(0, 0)));
        assert_eq!(clip.video.len(), 8 * FPS as usize);
    }
}

#[cfg(test)]
mod tests {
    use rewind_core::audio::SYSTEM_TRACK;
    use rewind_core::config::Fps;
    use rewind_core::monitor::MonitorChoice;

    use super::*;

    fn with_run(test: impl FnOnce(&mut Run<'_>)) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            microphone: false,
            ..Config::default()
        };
        let settings = Settings {
            vendor: GpuVendor::Nvidia,
            encoder: EncoderSettings::default(),
            window: Duration::from_secs(10),
            microphone: false,
            output_dir: dir.path().to_owned(),
            start_paused: false,
            warn_admin_games: false,
            run_as_admin: false,
            shrinker: None,
        };
        let (inputs, _received) = std::sync::mpsc::channel();
        let mut recorded = Recorded::new();
        let mut screen = Screen::new(MonitorChoice::Automatic, Fps::Monitor, inputs.clone());
        let mut sounds = Sounds::new(&config, &inputs);
        let saver = Saver::start(|| {}).unwrap();
        test(&mut Run {
            pipeline: Pipeline::new(&settings, &mut recorded, Posters::default()),
            screen: &mut screen,
            saver: &saver,
            sounds: &mut sounds,
            game_screen: None,
        });
        drop(saver);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    fn sound() -> Input {
        let packet = AudioPacket {
            pts: now(),
            duration: Duration::from_millis(10),
            dts: now(),
            keyframe: true,
            data: vec![0.5; 960].into(),
        };
        Input::Audio(SYSTEM_TRACK, packet)
    }

    fn held(run: &Run<'_>) -> usize {
        run.pipeline.recorded.buffer.memory_bytes()
    }

    #[test]
    fn nothing_is_kept_while_paused() {
        with_run(|run| {
            assert!(run.handle(sound()).is_none());
            assert!(held(run) > 0);
            assert!(run.handle(Input::SetPaused(true)).is_none());
            assert_eq!(held(run), 0);
            assert!(run.handle(sound()).is_none());
            assert_eq!(held(run), 0);
        });
    }

    #[test]
    fn a_paused_recording_does_not_start_again_by_itself() {
        with_run(|run| {
            run.handle(Input::SetPaused(true));
            for input in [Input::Resumed, Input::ScreensChanged, Input::Save] {
                assert!(run.handle(input).is_none());
            }
            run.check();
            assert!(!run.screen.is_running());
            assert!(run.pipeline.paused);
        });
    }

    #[test]
    fn saving_without_a_recording_makes_no_clip() {
        with_run(|run| assert!(run.handle(Input::Save).is_none()));
    }

    #[test]
    fn new_settings_keep_the_pause() {
        with_run(|run| {
            run.handle(Input::SetPaused(true));
            let ended = run.handle(Input::Reload(Box::default()));
            assert!(matches!(ended, Some(Ended::Reload { paused: true, .. })));
        });
    }

    #[test]
    fn stopping_passes_on_the_reason() {
        with_run(|run| {
            let ended = run.handle(Input::Stop(Some("why".to_owned())));
            assert!(matches!(ended, Some(Ended::Stopped(Some(reason))) if reason == "why"));
        });
    }
}
