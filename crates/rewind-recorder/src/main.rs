#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod pipeline;
mod stats;

use std::process::ExitCode;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use rewind_core::audio::{AudioFormat, AudioStamper};
use rewind_core::config::{Config, Fps};
use rewind_core::games::Game;
use rewind_core::platform::{
    AudioDevice, AudioEvent, AudioSource, AudioSourceKind, Capture, CaptureEvent, CaptureOptions,
    CaptureTarget, GameDetector, Hotkeys,
};
use rewind_core::{config, log, paths};
use rewind_media::{EncoderSettings, Saver};
use rewind_platform_windows::{
    GpuFrame, WasapiAudio, WgcCapture, WinGameDetector, WinHotkeys, console_stop_finished,
    encoder_gpu, enter_background_mode, now, on_console_stop,
};

use pipeline::{Input, Settings};

const FALLBACK_FPS: u32 = 60;

fn main() -> ExitCode {
    let _log_guard = log::init(&paths::logs_dir(), "recorder").ok();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "recorder starting");
    let result = run();
    console_stop_finished();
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

    let mut capture = WgcCapture::default();
    let fps = frame_rate(&config, &capture);
    let settings = Settings {
        vendor: gpu.vendor,
        encoder: EncoderSettings {
            fps,
            ..EncoderSettings::default()
        },
        window: Duration::from_secs(u64::from(config.buffer_seconds)),
        output_dir: config.output_dir.clone(),
    };

    let (inputs, queue) = mpsc::channel();
    let stop = inputs.clone();
    if let Err(error) = on_console_stop(move || {
        let _ = stop.send(Input::Stop(None));
    }) {
        tracing::warn!("cannot catch Ctrl+C: {error}");
    }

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

    capture
        .start(
            &CaptureTarget::Primary,
            CaptureOptions {
                max_fps: Some(fps),
                cursor: true,
            },
            Box::new(capture_sink(inputs.clone())),
        )
        .map_err(|e| format!("cannot capture the screen: {e}"))?;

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
    if let Err(error) = games.start(Box::new(move |game| {
        log_focus(game.as_ref());
        let _ = focus.send(Input::Focus(game, now()));
    })) {
        tracing::warn!("{error}");
    }

    drop(inputs);

    let saver = Saver::start(enter_background_mode)
        .map_err(|e| format!("cannot start the clip saver: {e}"))?;
    tracing::info!("recording");
    let stopped = pipeline::run(&queue, &settings, &saver);

    hotkeys.unregister(hotkey);
    games.stop();
    capture.stop();
    audio.stop();
    drop(saver);
    stopped.map_or(Ok(()), Err)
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

fn frame_rate(config: &Config, capture: &WgcCapture) -> u32 {
    match config.fps {
        Fps::Fixed(fps) => fps,
        Fps::Monitor => capture
            .monitors()
            .ok()
            .and_then(|monitors| monitors.into_iter().find(|m| m.primary))
            .map(|m| m.refresh_rate)
            .filter(|&rate| rate > 0)
            .unwrap_or(FALLBACK_FPS),
    }
}

fn capture_sink(inputs: Sender<Input>) -> impl FnMut(CaptureEvent<GpuFrame>) + Send {
    move |event| {
        let input = match event {
            CaptureEvent::Frame { frame, timestamp } => Input::Frame(frame, timestamp),
            CaptureEvent::Resized { .. } => Input::Resized,
            CaptureEvent::Closed => Input::Stop(Some("the screen capture closed".to_owned())),
            CaptureEvent::Lost(reason) => {
                Input::Stop(Some(format!("screen capture lost: {reason}")))
            }
        };
        let _ = inputs.send(input);
    }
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
