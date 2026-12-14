#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod crash;
mod pipeline;
mod screen;
mod stats;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use rewind_core::audio::{AudioFormat, AudioStamper};
use rewind_core::games::Game;
use rewind_core::platform::{
    AudioDevice, AudioEvent, AudioSource, AudioSourceKind, GameDetector, Hotkeys, SystemEvent,
};
use rewind_core::tray::TrayCommand;
use rewind_core::{config, log, paths};
use rewind_media::{EncoderSettings, Saver};
use rewind_platform_windows::{
    Banner, SystemEvents, Tray, TrayHandler, WasapiAudio, WinGameDetector, WinHotkeys, encoder_gpu,
    enter_background_mode, now, on_console_stop, open_folder, single_instance, stop_finished,
};

use pipeline::{Input, Settings};
use screen::Screen;

const INSTANCE: &str = "Rewind.Recorder";
const WAIT_AFTER_CRASH: Duration = Duration::from_secs(30);
const ENDING_REASON: &str = "Saving a clip";

fn main() -> ExitCode {
    let _log_guard = log::init(&paths::logs_dir(), "recorder").ok();
    let restarts = rewind_core::crash::restarts_from_args(std::env::args());
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        restarts,
        "recorder starting"
    );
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
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            tracing::error!("cannot check for another Rewind: {error}");
            return ExitCode::FAILURE;
        }
    };
    crash::install(restarts);
    let result = run();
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

fn run() -> Result<(), String> {
    let config = config::load(&paths::config_file()).map_err(|e| e.to_string())?;
    let hotkey = config
        .hotkey
        .ok_or("no hotkey set in the config, clips cannot be saved")?;
    let gpu = encoder_gpu().ok_or("no NVIDIA or AMD GPU found")?;
    tracing::info!(gpu = %gpu.name, %hotkey, output_dir = %config.output_dir.display(), "config loaded");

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
        output_dir: config.output_dir.clone(),
    };
    let stop = inputs.clone();
    if let Err(error) = on_console_stop(move || {
        let _ = stop.send(Input::Stop(None));
    }) {
        tracing::warn!("cannot catch Ctrl+C: {error}");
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
    let _finish_on_error = FinishOnDrop;

    let mut hotkeys = WinHotkeys::start().map_err(|e| format!("cannot start hotkeys: {e}"))?;
    let save = inputs.clone();
    hotkeys
        .register(
            hotkey,
            Box::new(move || {
                let _ = save.send(Input::Save);
            }),
        )
        .map_err(|e| e.to_string())?;

    let mut audio = WasapiAudio::default();
    if let Err(error) = audio.start(
        AudioSourceKind::SystemOutput,
        &AudioDevice::Default,
        Box::new(audio_sink(inputs.clone())),
    ) {
        tracing::warn!("recording without sound: {error}");
    }

    let mut games = WinGameDetector::new(config.game_rules());
    let focus = inputs.clone();
    if let Err(error) = games.start(Box::new(move |focused| {
        log_focus(focused.as_ref().map(|f| &f.game));
        let _ = focus.send(Input::Focus(focused, now()));
    })) {
        tracing::warn!("{error}");
    }

    let mut tray = Tray::start(tray_handler(inputs.clone(), config.output_dir.clone()))
        .inspect_err(|error| tracing::warn!("running without a tray icon: {error}"))
        .ok();

    drop(inputs);

    let mut banner = Banner::start()
        .inspect_err(|error| tracing::warn!("saving without a banner: {error}"))
        .ok();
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
    );

    hotkeys.unregister(hotkey);
    if let Some(tray) = tray.as_mut() {
        tray.stop();
    }
    games.stop();
    screen.stop();
    audio.stop();
    drop(saver);
    if let Some(banner) = banner.as_mut() {
        banner.stop();
    }
    stop_finished();
    if let Some(system) = system.as_mut() {
        system.stop();
    }
    stopped.map_or(Ok(()), Err)
}

struct FinishOnDrop;

impl Drop for FinishOnDrop {
    fn drop(&mut self) {
        stop_finished();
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

fn tray_handler(inputs: Sender<Input>, clips: PathBuf) -> TrayHandler {
    Box::new(move |command| match command {
        TrayCommand::TogglePause => {
            let _ = inputs.send(Input::TogglePause);
        }
        TrayCommand::OpenFolder => {
            if let Err(error) = open_folder(&clips) {
                tracing::warn!("{error}");
            }
        }
        TrayCommand::Quit => {
            tracing::info!("quit from the tray");
            let _ = inputs.send(Input::Stop(None));
        }
    })
}

fn audio_sink(inputs: Sender<Input>) -> impl FnMut(AudioEvent<'_>) + Send {
    let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
    move |event| match event {
        AudioEvent::Chunk(chunk) => match stamper.stamp(&chunk) {
            Ok(Some(packet)) => {
                let _ = inputs.send(Input::Audio(packet));
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("audio chunk dropped: {error}"),
        },
        AudioEvent::DefaultDeviceChanged => {
            tracing::info!("following the new default audio output");
            stamper.resync();
        }
        AudioEvent::DeviceLost => {
            tracing::warn!("audio output lost, waiting for a new one");
            stamper.resync();
        }
    }
}
