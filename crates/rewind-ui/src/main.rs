#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod crash;
mod format;
#[cfg(windows)]
mod frame;
#[cfg(windows)]
mod graphics;
mod grid;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod onboarding;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod settings;
#[cfg_attr(not(windows), allow(dead_code))]
mod storage;
#[cfg(windows)]
mod whats_new;

use std::process::ExitCode;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
use rewind_core::status::APP_INSTANCE;
use rewind_core::{config, log, paths};
#[cfg(windows)]
use rewind_platform_windows::{InstanceLock, show_running_app, single_instance};
use slint::ComponentHandle;

#[cfg(windows)]
const WAIT_FOR_CLOSING_APP: Duration = Duration::from_secs(70);
#[cfg(windows)]
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

mod ui {
    #![allow(
        clippy::all,
        clippy::pedantic,
        clippy::restriction,
        unused_qualifications
    )]
    slint::include_modules!();
}

use ui::App;

fn main() -> ExitCode {
    let _log_guard = log::init(&paths::logs_dir(), "ui").ok();
    #[cfg(windows)]
    crash::install();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "ui starting");
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// None when another app is open, which then comes to the front. One that is still starting has
/// no window yet, and one that is closing may still save something.
#[cfg(windows)]
fn only_app() -> Result<Option<InstanceLock>, String> {
    let claim = |wait| single_instance(APP_INSTANCE, wait).map_err(|error| error.to_string());
    let give_up = Instant::now() + WAIT_FOR_CLOSING_APP;
    let mut lock = claim(Duration::ZERO)?;
    while lock.is_none() && !show_running_app() && Instant::now() < give_up {
        lock = claim(LOOK_AGAIN_AFTER)?;
    }
    Ok(lock)
}

fn run() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    let _instance = match only_app() {
        Ok(None) => {
            tracing::info!("the app is already open");
            return Ok(());
        }
        Ok(lock) => lock,
        Err(error) => {
            tracing::warn!("cannot check for another app: {error}");
            None
        }
    };
    rewind_media::quiet_ffmpeg_logs();
    slint::BackendSelector::new()
        .with_winit_window_attributes_hook(|attributes| {
            let attributes = attributes
                .with_transparent(true)
                .with_theme(Some(slint::winit_030::winit::window::Theme::Dark));
            #[cfg(windows)]
            let attributes = frame::window_attributes(attributes);
            attributes
        })
        .select()?;
    let app = App::new()?;
    app.on_minimize_window({
        let app = app.as_weak();
        move || {
            if let Some(app) = app.upgrade() {
                app.window().set_minimized(true);
            }
        }
    });
    app.on_close_window(|| {
        let _ = slint::quit_event_loop();
    });
    #[cfg(windows)]
    player::connect(&app);
    #[cfg(windows)]
    let library = library::start(
        &app,
        config::load_or_default(&paths::config_file()).0.output_dir,
        settings::start(&app),
    );
    #[cfg(windows)]
    onboarding::start(&app);
    #[cfg(windows)]
    whats_new::start(&app);
    app.show()?;
    #[cfg(windows)]
    let _frame = frame::attach_when_shown(&app);
    slint::run_event_loop()?;
    #[cfg(windows)]
    {
        app.global::<ui::Playback>().invoke_close();
        app.hide()?;
        library.finish();
    }
    tracing::info!("ui closed");
    Ok(())
}
