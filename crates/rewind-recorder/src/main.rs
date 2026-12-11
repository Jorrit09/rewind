#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use rewind_core::{config, log, paths};

fn main() -> ExitCode {
    let _log_guard = log::init(&paths::logs_dir(), "recorder").ok();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "recorder starting");

    let config = match config::load(&paths::config_file()) {
        Ok(config) => config,
        Err(e) => {
            tracing::error!("{e}");
            return ExitCode::FAILURE;
        }
    };

    match config.hotkey {
        Some(hotkey) => tracing::info!(%hotkey, "hotkey set"),
        None => tracing::warn!("no hotkey set, clips cannot be saved"),
    }
    tracing::info!(
        buffer_seconds = config.buffer_seconds,
        fps = ?config.fps,
        output_dir = %config.output_dir.display(),
        "config loaded"
    );
    ExitCode::SUCCESS
}
