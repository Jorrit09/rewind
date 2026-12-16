use std::backtrace::Backtrace;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rewind_core::{crash, paths};
use rewind_media::SAVER_THREAD;
use rewind_platform_windows::{local_time, on_fatal_exception};

static STARTED: OnceLock<(Instant, u32)> = OnceLock::new();
static CRASHED: AtomicBool = AtomicBool::new(false);

pub fn install(restarts: u32) {
    let _ = STARTED.set((Instant::now(), restarts));
    std::panic::set_hook(Box::new(|info| {
        if std::thread::current().name() == Some(SAVER_THREAD) {
            tracing::error!("saving a clip failed: {info}");
            return;
        }
        crashed(info.to_string());
        std::process::abort();
    }));
    on_fatal_exception(crashed);
}

fn crashed(what: String) {
    if CRASHED.swap(true, Ordering::SeqCst) {
        loop {
            std::thread::park();
        }
    }
    let (started, restarts) = STARTED.get().copied().unwrap_or((Instant::now(), 0));
    let uptime = started.elapsed();
    let restart = crash::next_restart(restarts, uptime).filter(|_| !cfg!(debug_assertions));
    if let Some(next) = restart {
        relaunch(next);
    }
    tracing::error!("crashed: {what}");
    let backtrace = Backtrace::force_capture().to_string();
    let report = crash::report(env!("CARGO_PKG_VERSION"), uptime, &what, &backtrace);
    let path = paths::logs_dir().join(crash::report_name(local_time()));
    if let Err(error) = std::fs::write(&path, report) {
        tracing::error!("cannot write the crash report: {error}");
    }
}

fn relaunch(restarts: u32) {
    let started = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args([crash::RESTARTS_ARG, &restarts.to_string()])
            .spawn()
    });
    if let Err(error) = started {
        tracing::error!("cannot restart after the crash: {error}");
    }
}
