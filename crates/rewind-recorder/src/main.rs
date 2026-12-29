#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod control;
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
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use rewind_core::audio::SYSTEM_TRACK;
use rewind_core::autostart::StartMode;
use rewind_core::banner::{BannerKind, BannerMessage};
use rewind_core::config::Config;
use rewind_core::games::Game;
use rewind_core::hotkey::Hotkey;
use rewind_core::platform::{
    AudioDevice, AudioSource, AudioSourceKind, GameDetector, GpuInfo, Hotkeys, SystemEvent,
};
use rewind_core::status::HOTKEY_CHOICE;
use rewind_core::tray::{self, TrayCommand};
use rewind_core::{config, log, paths};
use rewind_media::{EncoderSettings, Saver};

use rewind_platform_windows::{
    Banner, FileWatch, InfoLines, SystemEvents, Tray, TrayHandler, TrayUpdates, WasapiAudio,
    WinGameDetector, WinHotkeys, announce_status, app_in_front, encoder_gpu, enter_background_mode,
    instance_running, now, on_console_stop, open_app, open_app_settings, open_folder,
    running_as_admin, single_instance, stay_on_time, stop_finished,
};

use control::Control;
use pipeline::{Ended, Input, Posters, Recorded, Settings};
use screen::{FALLBACK_FPS, Screen};
use shrinker::Shrinker;
use sound::Sounds;
use update::Updates;

pub(crate) use rewind_core::status::RECORDER_INSTANCE as INSTANCE;
const WAIT_AFTER_CRASH: Duration = Duration::from_secs(30);
const ENDING_REASON: &str = "Saving a clip";
const GPU_TRIES: u32 = 5;
const TRY_GPU_AGAIN_AFTER: Duration = Duration::from_secs(2);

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
    install::sync_autostart(first_run);
    let updates = Updates::start(config.check_for_updates);
    let shrinker = Shrinker::start(config.shrink_clips, config.shrink_fps, &config.output_dir);
    let mut notice = error.map(|error| {
        tracing::warn!("{error}, using the default settings");
        BannerMessage::settings_error(&error.summary())
    });
    let control = Control::default();
    let console = control.clone();
    if let Err(error) = on_console_stop(move || {
        QUIT_REQUESTED.store(true, Ordering::SeqCst);
        console.send(Input::Stop(None));
    }) {
        tracing::warn!("cannot catch Ctrl+C: {error}");
    }
    let saver = Saver::start(enter_background_mode)
        .map_err(|e| format!("cannot start the clip saver: {e}"))?;
    let banner = Banner::start()
        .inspect_err(|error| tracing::warn!("saving without a banner: {error}"))
        .ok();
    let mut paused = false;
    let mut lasting = Lasting {
        updates,
        shrinker,
        control,
        tray: None,
        recorded: Recorded::new(),
        saver: Some(saver),
        banner,
    };
    loop {
        match run(&path, &config, notice.take(), paused, &mut lasting)? {
            Ended::Stopped(None) => return Ok(()),
            Ended::Stopped(Some(error)) => return Err(error),
            Ended::Reload { .. } if QUIT_REQUESTED.load(Ordering::SeqCst) => return Ok(()),
            Ended::Reload {
                config: next,
                paused: was_paused,
            } => {
                tracing::info!("settings changed, starting again");
                if start_mode(&next) != start_mode(&config) {
                    install::sync_autostart(true);
                }
                lasting.updates.set_enabled(next.check_for_updates);
                lasting
                    .shrinker
                    .configure(next.shrink_clips, next.shrink_fps);
                if next.output_dir != config.output_dir {
                    lasting
                        .shrinker
                        .clips_folder_changed(&config.output_dir, &next.output_dir);
                }
                config = *next;
                paused = was_paused;
                notice = (!app_in_front()).then(BannerMessage::settings_applied);
            }
        }
    }
}

/// What stays while recording starts again with new settings.
struct Lasting {
    updates: Updates,
    shrinker: Shrinker,
    control: Control,
    tray: Option<Tray>,
    recorded: Recorded,
    /// None once recording has stopped for good.
    saver: Option<Saver>,
    banner: Option<Banner>,
}

fn run(
    path: &Path,
    config: &Config,
    mut notice: Option<BannerMessage>,
    start_paused: bool,
    lasting: &mut Lasting,
) -> Result<Ended, String> {
    let Lasting {
        updates,
        shrinker,
        control,
        tray,
        recorded,
        saver,
        banner,
    } = lasting;
    let saving = saver.as_ref().ok_or("the clip saver has stopped")?;
    let gpu = wait_for_gpu().ok_or("no NVIDIA or AMD GPU found")?;
    let hotkey = config.hotkey.map(|h| h.to_string());
    tracing::info!(gpu = %gpu.name, hotkey = hotkey.as_deref().unwrap_or("none"), output_dir = %config.output_dir.display(), "config loaded");

    let (inputs, queue) = mpsc::channel();
    let mut screen = Screen::new(config.monitor.clone(), config.fps, inputs.clone());
    // Without a screen, recording starts once there is one.
    let fps = screen.start().unwrap_or_else(|error| {
        tracing::warn!("cannot capture the screen yet: {error}");
        FALLBACK_FPS
    });
    let window = Duration::from_secs(u64::from(config.buffer_seconds));
    let settings = Settings {
        vendor: gpu.vendor,
        encoder: EncoderSettings {
            fps,
            window,
            ..EncoderSettings::default()
        },
        window,
        microphone: config.microphone,
        output_dir: config.output_dir.clone(),
        start_paused,
        warn_admin_games: config.hotkey.is_some() && !running_as_admin(),
        run_as_admin: config.run_as_admin,
        shrinker: config.shrink_clips.then(|| shrinker.clone()),
    };
    control.connect(&inputs, &config.output_dir);
    if QUIT_REQUESTED.load(Ordering::SeqCst) {
        let _ = inputs.send(Input::Stop(None));
    }

    let mut system = follow_system(&inputs);
    let mut finish_on_error = FinishOnDrop(true);

    let mut hotkeys = WinHotkeys::start().map_err(|e| format!("cannot start hotkeys: {e}"))?;
    if config.hotkey.is_none() {
        tracing::warn!("no hotkey set in the config, clips cannot be saved");
    }
    let hotkey = config
        .hotkey
        .filter(|hotkey| register_hotkey(&mut hotkeys, *hotkey, &inputs));
    if let Some(taken) = config.hotkey
        && hotkey.is_none()
        && notice.as_ref().is_none_or(|n| n.kind != BannerKind::Setup)
    {
        notice = Some(BannerMessage::hotkey_taken(&taken.to_string()));
    }

    let mut audio = WasapiAudio::default();
    if let Err(error) = audio.start(
        AudioSourceKind::SystemOutput,
        &AudioDevice::Default,
        Box::new(sound::sink(inputs.clone(), SYSTEM_TRACK)),
    ) {
        tracing::warn!("recording without sound: {error}");
    }
    let mut sounds = Sounds::new(config, &inputs);
    sounds.start();

    let mut games = follow_games(config, &inputs, updates, shrinker);

    if tray.is_some() {
        announce_status();
    } else {
        *tray = Tray::start(
            tray_handler(control.clone()),
            info_lines(updates.clone(), shrinker.clone()),
            tray_updates(updates.clone(), control.clone()),
        )
        .inspect_err(|error| tracing::warn!("running without a tray icon: {error}"))
        .ok();
    }

    let mut watch = watch_settings(path, config.clone(), inputs.clone());
    drop(inputs);

    if let (Some(banner), Some(notice)) = (&*banner, notice) {
        banner.poster().show(notice);
    }
    tracing::info!("recording");
    stay_on_time();
    let stopped = pipeline::run(
        &queue,
        &settings,
        recorded,
        &mut screen,
        saving,
        Posters {
            banner: banner.as_ref().map(Banner::poster),
            tray: tray.as_ref().map(Tray::poster),
        },
        &mut sounds,
    );
    control.disconnect(&queue);

    if let Some(watch) = watch.as_mut() {
        watch.stop();
    }
    if let Some(hotkey) = hotkey {
        hotkeys.unregister(hotkey);
    }
    let again = matches!(stopped, Ended::Reload { .. });
    if !again {
        *tray = None;
    }
    games.stop();
    screen.stop();
    audio.stop();
    sounds.stop();
    if again {
        finish_on_error.0 = false;
    } else {
        *saver = None;
        if let Some(banner) = banner.as_mut() {
            banner.stop();
        }
        stop_finished();
    }
    if let Some(system) = system.as_mut() {
        system.stop();
    }
    Ok(stopped)
}

fn register_hotkey(hotkeys: &mut WinHotkeys, hotkey: Hotkey, inputs: &Sender<Input>) -> bool {
    let save = inputs.clone();
    hotkeys
        .register(
            hotkey,
            Box::new(move || {
                if !instance_running(HOTKEY_CHOICE) {
                    let _ = save.send(Input::Save);
                }
            }),
        )
        .inspect_err(|error| tracing::warn!("{error}"))
        .is_ok()
}

fn follow_system(inputs: &Sender<Input>) -> Option<SystemEvents> {
    let inputs = inputs.clone();
    SystemEvents::start(
        ENDING_REASON,
        Box::new(move |event| {
            let input = match event {
                SystemEvent::Resumed => Input::Resumed,
                SystemEvent::ScreensChanged => Input::ScreensChanged,
                SystemEvent::Ending => Input::Stop(None),
            };
            let _ = inputs.send(input);
        }),
    )
    .inspect_err(|error| tracing::warn!("cannot follow sleep and sign-out: {error}"))
    .ok()
}

fn follow_games(
    config: &Config,
    inputs: &Sender<Input>,
    updates: &Updates,
    shrinker: &Shrinker,
) -> WinGameDetector {
    let mut games = WinGameDetector::new(config.game_rules());
    let (inputs, updates, shrinker) = (inputs.clone(), updates.clone(), shrinker.clone());
    if let Err(error) = games.start(Box::new(move |focused| {
        log_focus(focused.as_ref().map(|f| &f.game));
        updates.set_game_in_focus(focused.is_some());
        shrinker.set_game_in_focus(focused.is_some());
        let _ = inputs.send(Input::Focus(focused, now()));
    })) {
        tracing::warn!("{error}");
    }
    games
}

/// The graphics card can be missing for a moment, such as while its driver restarts.
fn wait_for_gpu() -> Option<GpuInfo> {
    for _ in 1..GPU_TRIES {
        let gpu = encoder_gpu();
        if gpu.is_some() || QUIT_REQUESTED.load(Ordering::SeqCst) {
            return gpu;
        }
        tracing::warn!("no NVIDIA or AMD GPU, trying again");
        std::thread::sleep(TRY_GPU_AGAIN_AFTER);
    }
    encoder_gpu()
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

fn tray_updates(updates: Updates, control: Control) -> TrayUpdates {
    let ready = updates.clone();
    TrayUpdates {
        ready: Box::new(move || ready.ready()),
        install: Box::new(move || {
            let started = updates.install();
            if started {
                QUIT_REQUESTED.store(true, Ordering::SeqCst);
                control.send(Input::Stop(None));
            }
            started
        }),
    }
}

fn tray_handler(control: Control) -> TrayHandler {
    Box::new(move |command| match command {
        TrayCommand::OpenApp => show_app(),
        TrayCommand::SetPaused(paused) => {
            control.send(Input::SetPaused(paused));
        }
        TrayCommand::OpenFolder => {
            if let Err(error) = open_folder(&control.clips_folder()) {
                tracing::warn!("{error}");
            }
        }
        TrayCommand::OpenSettings => {
            if let Err(error) = open_app_settings() {
                tracing::warn!("{error}");
            }
        }
        TrayCommand::Quit => {
            tracing::info!("quit from the tray");
            control.send(Input::Stop(None));
        }
    })
}
