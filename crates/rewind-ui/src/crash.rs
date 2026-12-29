use std::sync::OnceLock;
use std::time::Instant;

use rewind_core::{crash, paths};
use rewind_platform_windows::{calls, local_time, on_fatal_exception};

static STARTED: OnceLock<Instant> = OnceLock::new();

/// Leaves a report when something in the app crashes, next to those of the recorder.
pub fn install() {
    let _ = STARTED.set(Instant::now());
    std::panic::set_hook(Box::new(|info| write(info.to_string(), calls())));
    on_fatal_exception(write);
}

fn write(what: String, calls: String) {
    tracing::error!("crashed: {what}");
    let uptime = STARTED.get().map(Instant::elapsed).unwrap_or_default();
    let report = crash::report(
        "The Rewind app",
        env!("CARGO_PKG_VERSION"),
        uptime,
        &what,
        &calls,
    );
    let path = paths::logs_dir().join(crash::report_name(local_time()));
    if let Err(error) = std::fs::write(&path, report) {
        tracing::error!("cannot write the crash report: {error}");
    }
}
