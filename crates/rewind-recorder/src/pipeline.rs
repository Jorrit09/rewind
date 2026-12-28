use crate::shrinker::Shrinker;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rewind_core::audio::{AudioFormat, TRACK_COUNT};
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
    EncoderSettings, PictureError, SaveRequest, Saver, VideoEncoder, VideoFormat, make_thumbnails,
    open_encoder, save_icon,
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
    pub output_dir: PathBuf,
    pub start_paused: bool,
    pub warn_admin_games: bool,
    pub run_as_admin: bool,
    pub shrinker: Option<Shrinker>,
}

pub fn run(
    inputs: &Receiver<Input>,
    settings: &Settings,
    screen: &mut Screen,
    saver: &Saver,
    banner: Option<BannerPoster>,
    tray: Option<TrayPoster>,
    sounds: &mut Sounds,
) -> Ended {
    let mut pipeline = Pipeline {
        settings,
        banner,
        tray,
        paused: false,
        reported: None,
        encoder_settings: settings.encoder,
        buffer: ReplayBuffer::new(settings.window, TRACK_COUNT),
        encoder: None,
        retry_at: None,
        packets: Vec::new(),
        stats: Stats::new(),
        focus: FocusHistory::new(settings.window),
        warned_admin_games: HashSet::new(),
    };
    let mut game_screen: Option<(WindowId, MonitorId)> = None;
    let mut next_check = Instant::now() + CHECK_SCREEN_EVERY;
    if settings.start_paused {
        sounds.stop();
        pipeline.pause(screen);
    }
    pipeline.report_status(screen);
    loop {
        let wait = next_check.saturating_duration_since(Instant::now());
        let input = match inputs.recv_timeout(wait) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ended::Stopped(None),
        };
        if Instant::now() >= next_check {
            next_check = Instant::now() + CHECK_SCREEN_EVERY;
            sounds.game.stop_when_closed();
            let game_closed = game_screen
                .take_if(|(window, _)| !window_exists(*window))
                .is_some();
            if !pipeline.paused && (game_closed || screen.needs_check()) {
                pipeline.follow(screen, game_screen.as_ref().map(|(_, monitor)| monitor));
            }
        }
        let Some(input) = input else {
            pipeline.report_status(screen);
            continue;
        };
        match input {
            Input::Frame(frame, time, session)
                if !pipeline.paused && session == screen.session() =>
            {
                pipeline.encode(frame, time);
            }
            Input::Resized(session) if session == screen.session() => pipeline.close_encoder(),
            Input::Frame(..) | Input::Resized(_) => {}
            Input::CaptureEnded(session, reason) => screen.ended(session, &reason),
            Input::Audio(track, packet) if !pipeline.paused => pipeline.push_audio(track, packet),
            Input::Audio(..) => {}
            Input::Save if pipeline.paused => pipeline.notify(BannerMessage::paused()),
            Input::Save => pipeline.save(saver),
            Input::SetPaused(paused) if paused == pipeline.paused => {}
            Input::SetPaused(false) => {
                tracing::info!("recording resumed");
                pipeline.paused = false;
                sounds.start();
                pipeline.follow(screen, game_screen.as_ref().map(|(_, monitor)| monitor));
            }
            Input::SetPaused(true) => {
                sounds.stop();
                pipeline.pause(screen);
            }
            Input::Resumed => {
                screen.ended(screen.session(), "resumed from sleep");
                if !pipeline.paused {
                    pipeline.follow(screen, game_screen.as_ref().map(|(_, monitor)| monitor));
                }
            }
            Input::Focus(focused, at) => {
                if let Some(focused) = &focused {
                    pipeline.warn_if_admin(focused);
                    sounds.game.follow(focused);
                    if !pipeline.paused {
                        sounds.game.start();
                    }
                }
                let (game, monitor) = focused.map_or((None, None), |f| {
                    (Some(f.game), f.monitor.map(|monitor| (f.window, monitor)))
                });
                pipeline.focus.focus(game, at);
                let moved = monitor.is_some();
                game_screen = monitor.or(game_screen);
                if !pipeline.paused && moved {
                    pipeline.follow(screen, game_screen.as_ref().map(|(_, monitor)| monitor));
                }
            }
            Input::Notice(message) => pipeline.notify(message),
            Input::Reload(config) => {
                return Ended::Reload {
                    config,
                    paused: pipeline.paused,
                };
            }
            Input::Stop(reason) => return Ended::Stopped(reason),
        }
        pipeline.report_status(screen);
        pipeline.stats.report_if_due(pipeline.buffer.memory_bytes());
    }
}

struct Pipeline<'a> {
    settings: &'a Settings,
    banner: Option<BannerPoster>,
    tray: Option<TrayPoster>,
    paused: bool,
    reported: Option<RecorderStatus>,
    encoder_settings: EncoderSettings,
    buffer: ReplayBuffer<Arc<VideoFormat>>,
    encoder: Option<Box<dyn VideoEncoder>>,
    retry_at: Option<Timestamp>,
    packets: Vec<VideoPacket>,
    stats: Stats,
    focus: FocusHistory,
    warned_admin_games: HashSet<PathBuf>,
}

impl Pipeline<'_> {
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
        self.buffer.clear();
    }

    fn report_status(&mut self, screen: &Screen) {
        if let Some(tray) = &self.tray {
            tray.set_monitor(screen.recorded());
        }
        let status = RecorderStatus::of(self.paused, screen.is_running(), self.retry_at.is_some());
        if self.reported == Some(status) {
            return;
        }
        self.reported = Some(status);
        tracing::info!(?status, "recorder status");
        if let Some(tray) = &self.tray {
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
                self.buffer.start_segment(encoder.format().clone());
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
        self.buffer.clear();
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
            if let Err(error) = self.buffer.push_video(packet) {
                tracing::warn!("video dropped until the next keyframe: {error}");
            }
        }
    }

    fn push_audio(&mut self, track: usize, packet: AudioPacket) {
        if let Err(error) = self.buffer.push_audio(track, packet) {
            tracing::debug!(track, "audio packet dropped: {error}");
        }
    }

    fn save(&self, saver: &Saver) {
        let Some(clip) = self.buffer.snapshot() else {
            tracing::warn!("nothing recorded yet, no clip saved");
            self.notify(BannerMessage::nothing_recorded());
            return;
        };
        let main_game = clip
            .start()
            .and_then(|start| self.focus.main_game(start, now()));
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
        let banner = self.banner.clone();
        let shrinker = self.settings.shrinker.clone();
        saver.save(
            SaveRequest {
                clip,
                audio_format: AudioFormat::STANDARD,
                dir: self.settings.output_dir.join(folder),
                stem,
            },
            Box::new(move |result| match result {
                Ok(path) => {
                    tracing::info!(path = %path.display(), "clip saved");
                    make_pictures(&path, exe.as_deref());
                    if let Some(shrinker) = &shrinker {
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
        if let Some(banner) = &self.banner {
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
