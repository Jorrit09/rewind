#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
use std::time::Duration;

#[cfg(windows)]
use rewind_core::status::APP_INSTANCE;
use rewind_core::{config, log, paths};
use slint::ComponentHandle;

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
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "ui starting");
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    let _instance = match rewind_platform_windows::single_instance(APP_INSTANCE, Duration::ZERO) {
        Ok(None) => {
            tracing::info!("the app is already open");
            rewind_platform_windows::show_running_app();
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
    let _library = library::start(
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
    tracing::info!("ui closed");
    Ok(())
}
