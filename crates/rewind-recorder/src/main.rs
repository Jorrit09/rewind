#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod crash;
mod install;
mod pipeline;
mod screen;
mod shrink;
mod shrinker;
mod sound;
mod stats;
mod update;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rewind_core::audio::GAME_TRACK;
use rewind_core::autostart::StartMode;
use rewind_core::banner::{BannerKind, BannerMessage};
use rewind_core::config::Config;
use rewind_core::games::Game;
use rewind_core::hotkey::Hotkey;
use rewind_core::platform::{
    AudioDevice, AudioSource, AudioSourceKind, GameDetector, Hotkeys, SystemEvent,
};
use rewind_core::tray::{self, TrayCommand};
use rewind_core::{config, log, paths};
use rewind_media::{EncoderSettings, Saver};

use rewind_platform_windows::{
    Banner, FileWatch, InfoLines, SystemEvents, Tray, TrayHandler, TrayUpdates, WasapiAudio,
    WinGameDetector, WinHotkeys, encoder_gpu, enter_background_mode, now, on_console_stop,
    open_app, open_file, open_folder, open_settings, running_as_admin, single_instance,
    stop_finished,
};

use pipeline::{Ended, Input, Settings};
use screen::Screen;
use shrinker::Shrinker;
use sound::Microphone;
use update::Updates;

pub(crate) use rewind_core::status::RECORDER_INSTANCE as INSTANCE;
const WAIT_AFTER_CRASH: Duration = Duration::from_secs(30);
const ENDING_REASON: &str = "Saving a clip";

static CONSOLE_STOP: Mutex<Option<Sender<Input>>> = Mutex::new(None);
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    if let Some(job) = rewind_core::shrink::ShrinkJob::from_args(std::env::args_os()) {
        return shrink::run(&job);
    }
    let _log_guard = if install::is_uninstalling() {
        None
    } else {
        log::init(&paths::logs_dir(), "recorder").ok()
    };
    let first_run = install::run_hooks();
    let restarts = rewind_core::crash::restarts_from_args(std::env::args());
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        restarts,
        "recorder starting"
    );
    let opens_app = rewind_core::autostart::opens_app(std::env::args(), running_as_admin());
    let wait = if restarts > 0 {
        WAIT_AFTER_CRASH
    } else {
        Duration::ZERO
    };
    let _instance = match single_instance(INSTANCE, wait) {
        Ok(Some(lock)) => lock,
        Ok(None) if restarts > 0 => {
            tracing::error!("the crashed recorder did not exit, not restarting");
            return ExitCode::FAILURE;
        }
        Ok(None) => {
            tracing::info!("Rewind is already running");
            if opens_app {
                show_app();
            }
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            tracing::error!("cannot check for another Rewind: {error}");
            return ExitCode::FAILURE;
        }
    };
    crash::install(restarts);
    if opens_app {
        show_app();
    }
    let result = run_until_quit(first_run);
    stop_finished();
    match result {
        Ok(()) => {
            tracing::info!("recorder stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn show_app() {
    if let Err(error) = open_app() {
        tracing::warn!("cannot open the app: {error}");
    }
}

fn start_mode(config: &Config) -> StartMode {
    StartMode::from_settings(config.autostart, config.run_as_admin)
}

fn run_until_quit(first_run: bool) -> Result<(), String> {
    let path = paths::config_file();
    if let Err(error) = config::create_if_missing(&path) {
        tracing::warn!("{error}");
    }
    let (mut config, error) = config::load_or_default(&path);
    if first_run
        && config.hotkey.is_none()
        && let Err(error) = open_file(&path)
    {
        tracing::warn!("{error}");
    }
    install::sync_autostart(start_mode(&config), first_run);
    let updates = Updates::start(config.check_for_updates);
    let shrinker = Shrinker::start(config.shrink_clips, config.shrink_fps, &config.output_dir);
    let mut notice = error.map(|error| {
        tracing::warn!("{error}, using the default settings");
        BannerMessage::settings_error(&error.summary())
    });
    if let Err(error) = on_console_stop(|| {
        QUIT_REQUESTED.store(true, Ordering::SeqCst);
        if let Some(inputs) = CONSOLE_STOP
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = inputs.send(Input::Stop(None));
        }
    }) {
        tracing::warn!("cannot catch Ctrl+C: {error}");
    }
    let mut paused = false;
    loop {
        match run(&path, &config, notice.take(), paused, &updates, &shrinker)? {
            Ended::Stopped(None) => return Ok(()),
            Ended::Stopped(Some(error)) => return Err(error),
            Ended::Reload { .. } if QUIT_REQUESTED.load(Ordering::SeqCst) => return Ok(()),
            Ended::Reload {
                config: next,
                paused: was_paused,
            } => {
                tracing::info!("settings changed, starting again");
                if start_mode(&next) != start_mode(&config) {
                    install::sync_autostart(start_mode(&next), true);
                }
                updates.set_enabled(next.check_for_updates);
                shrinker.configure(next.shrink_clips, next.shrink_fps);
                config = *next;
                paused = was_paused;
                notice = Some(BannerMessage::settings_applied());
            }
        }
    }
}

fn run(
    path: &Path,
    config: &Config,
    mut notice: Option<BannerMessage>,
    start_paused: bool,
    updates: &Updates,
    shrinker: &Shrinker,
) -> Result<Ended, String> {
    let gpu = encoder_gpu().ok_or("no NVIDIA or AMD GPU found")?;
    let hotkey = config.hotkey.map(|h| h.to_string());
    tracing::info!(gpu = %gpu.name, hotkey = hotkey.as_deref().unwrap_or("none"), output_dir = %config.output_dir.display(), "config loaded");

    let (inputs, queue) = mpsc::channel();
    let mut screen = Screen::new(config.monitor.clone(), config.fps, inputs.clone());
    let fps = screen
        .start()
        .map_err(|e| format!("cannot capture the screen: {e}"))?;
    let settings = Settings {
        vendor: gpu.vendor,
        encoder: EncoderSettings {
            fps,
            ..EncoderSettings::default()
        },
        window: Duration::from_secs(u64::from(config.buffer_seconds)),
        audio_tracks: if config.microphone { 2 } else { 1 },
        output_dir: config.output_dir.clone(),
        start_paused,
        warn_admin_games: config.hotkey.is_some() && !running_as_admin(),
        run_as_admin: config.run_as_admin,
        shrinker: config.shrink_clips.then(|| shrinker.clone()),
    };
    *CONSOLE_STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(inputs.clone());
    if QUIT_REQUESTED.load(Ordering::SeqCst) {
        let _ = inputs.send(Input::Stop(None));
    }

    let system_inputs = inputs.clone();
    let mut system = SystemEvents::start(
        ENDING_REASON,
        Box::new(move |event| {
            let input = match event {
                SystemEvent::Resumed => Input::Resumed,
                SystemEvent::Ending => Input::Stop(None),
            };
            let _ = system_inputs.send(input);
        }),
    )
    .inspect_err(|error| tracing::warn!("cannot follow sleep and sign-out: {error}"))
    .ok();
    let mut finish_on_error = FinishOnDrop(true);

    let mut hotkeys = WinHotkeys::start().map_err(|e| format!("cannot start hotkeys: {e}"))?;
    let hotkey = register_hotkey(&mut hotkeys, config.hotkey, &inputs)
        .map_err(|problem| {
            if notice.as_ref().is_none_or(|n| n.kind != BannerKind::Setup) {
                notice = Some(problem);
            }
        })
        .ok();

    let mut audio = WasapiAudio::default();
    if let Err(error) = audio.start(
        AudioSourceKind::SystemOutput,
        &AudioDevice::Default,
        Box::new(sound::sink(inputs.clone(), GAME_TRACK)),
    ) {
        tracing::warn!("recording without sound: {error}");
    }
    let mut microphone = Microphone::new(config, inputs.clone());
    microphone.start();

    let mut games = WinGameDetector::new(config.game_rules());
    let focus = inputs.clone();
    let focus_updates = updates.clone();
    let focus_shrinker = shrinker.clone();
    if let Err(error) = games.start(Box::new(move |focused| {
        log_focus(focused.as_ref().map(|f| &f.game));
        focus_updates.set_game_in_focus(focused.is_some());
        focus_shrinker.set_game_in_focus(focused.is_some());
        let _ = focus.send(Input::Focus(focused, now()));
    })) {
        tracing::warn!("{error}");
    }

    let mut tray = Tray::start(
        tray_handler(inputs.clone(), config.output_dir.clone(), path.to_owned()),
        info_lines(updates.clone(), shrinker.clone()),
        tray_updates(updates.clone(), inputs.clone()),
    )
    .inspect_err(|error| tracing::warn!("running without a tray icon: {error}"))
    .ok();

    let mut watch = watch_settings(path, config.clone(), inputs.clone());
    drop(inputs);

    let mut banner = Banner::start()
        .inspect_err(|error| tracing::warn!("saving without a banner: {error}"))
        .ok();
    if let (Some(banner), Some(notice)) = (&banner, notice) {
        banner.poster().show(notice);
    }
    let saver = Saver::start(enter_background_mode)
        .map_err(|e| format!("cannot start the clip saver: {e}"))?;
    tracing::info!("recording");
    let stopped = pipeline::run(
        &queue,
        &settings,
        &mut screen,
        &saver,
        banner.as_ref().map(Banner::poster),
        tray.as_ref().map(Tray::poster),
        &mut microphone,
    );

    if let Some(watch) = watch.as_mut() {
        watch.stop();
    }
    if let Some(hotkey) = hotkey {
        hotkeys.unregister(hotkey);
    }
    if let Some(tray) = tray.as_mut() {
        tray.stop();
    }
    games.stop();
    screen.stop();
    audio.stop();
    microphone.stop();
    drop(saver);
    if let Some(banner) = banner.as_mut() {
        banner.stop();
    }
    *CONSOLE_STOP.lock().unwrap_or_else(PoisonError::into_inner) = None;
    if matches!(stopped, Ended::Reload { .. }) {
        finish_on_error.0 = false;
    } else {
        stop_finished();
    }
    if let Some(system) = system.as_mut() {
        system.stop();
    }
    Ok(stopped)
}

fn register_hotkey(
    hotkeys: &mut WinHotkeys,
    hotkey: Option<Hotkey>,
    inputs: &Sender<Input>,
) -> Result<Hotkey, BannerMessage> {
    let Some(hotkey) = hotkey else {
        tracing::warn!("no hotkey set in the config, clips cannot be saved");
        return Err(BannerMessage::no_hotkey());
    };
    let save = inputs.clone();
    match hotkeys.register(
        hotkey,
        Box::new(move || {
            let _ = save.send(Input::Save);
        }),
    ) {
        Ok(()) => Ok(hotkey),
        Err(error) => {
            tracing::warn!("{error}");
            Err(BannerMessage::hotkey_taken(&hotkey.to_string()))
        }
    }
}

/// Restarts recording when the settings file changes, or shows what is wrong with it.
fn watch_settings(path: &Path, current: Config, inputs: Sender<Input>) -> Option<FileWatch> {
    let file = path.to_owned();
    let mut seen = fs::read(&file).ok();
    if let Ok(next) = config::load(&file)
        && next != current
    {
        let _ = inputs.send(Input::Reload(Box::new(next)));
    }
    FileWatch::start(
        path,
        Box::new(move || {
            let text = fs::read(&file).ok();
            if text == seen {
                return;
            }
            seen = text;
            let input = match config::load(&file) {
                Ok(next) if next == current => return,
                Ok(next) => Input::Reload(Box::new(next)),
                Err(error) => {
                    tracing::warn!("{error}");
                    Input::Notice(BannerMessage::settings_error(&error.summary()))
                }
            };
            let _ = inputs.send(input);
        }),
    )
    .inspect_err(|error| tracing::warn!("settings changes need a restart: {error}"))
    .ok()
}

/// Tells a waiting sign-out or console close that Rewind is done, unless it is only
/// starting again with new settings.
struct FinishOnDrop(bool);

impl Drop for FinishOnDrop {
    fn drop(&mut self) {
        if self.0 {
            stop_finished();
        }
    }
}

fn log_focus(game: Option<&Game>) {
    match game {
        Some(game) => tracing::info!(
            name = %game.name,
            source = ?game.source,
            exe = %game.exe.display(),
            "game in focus"
        ),
        None => tracing::info!("no game in focus"),
    }
}

fn info_lines(updates: Updates, shrinker: Shrinker) -> InfoLines {
    Box::new(move || {
        let version = tray::version_label(env!("CARGO_PKG_VERSION"), updates.ready().as_deref());
        shrinker.label().into_iter().chain([version]).collect()
    })
}

fn tray_updates(updates: Updates, inputs: Sender<Input>) -> TrayUpdates {
    let ready = updates.clone();
    TrayUpdates {
        ready: Box::new(move || ready.ready()),
        install: Box::new(move || {
            let started = updates.install();
            if started {
                QUIT_REQUESTED.store(true, Ordering::SeqCst);
                let _ = inputs.send(Input::Stop(None));
            }
            started
        }),
    }
}

fn tray_handler(inputs: Sender<Input>, clips: PathBuf, settings: PathBuf) -> TrayHandler {
    Box::new(move |command| match command {
        TrayCommand::OpenApp => show_app(),
        TrayCommand::SetPaused(paused) => {
            let _ = inputs.send(Input::SetPaused(paused));
        }
        TrayCommand::OpenFolder => {
            if let Err(error) = open_folder(&clips) {
                tracing::warn!("{error}");
            }
        }
        TrayCommand::OpenSettings => {
            if let Err(error) = open_settings(&settings) {
                tracing::warn!("{error}");
            }
        }
        TrayCommand::Quit => {
            tracing::info!("quit from the tray");
            let _ = inputs.send(Input::Stop(None));
        }
    })
}
