use std::path::PathBuf;
use std::time::Duration;

use rewind_core::{config, paths};
use rewind_platform_windows::{ask_running_to_quit, remove_later, single_instance};
use velopack::VelopackApp;

use crate::INSTANCE;

pub const APP_ID: &str = "Rewind.App";
const UNINSTALL_HOOK: &str = "--veloapp-uninstall";
const UPDATE_HOOK: &str = "--veloapp-obsolete";
const WAIT_FOR_QUIT: Duration = Duration::from_secs(12);
const INSTALLER_DIR: &str = "velopack";
const SHARED_SETUP_LOG: &str = "velopack.log";

pub fn is_uninstalling() -> bool {
    std::env::args().nth(1).as_deref() == Some(UNINSTALL_HOOK)
}

/// Handles the installer hooks, which exit the process, and reports whether this is
/// the first start after installing.
pub fn run_hooks() -> bool {
    match std::env::args().nth(1).as_deref() {
        Some(UNINSTALL_HOOK) => {
            stop_running_recorder();
            remove_everything_but_clips();
        }
        Some(UPDATE_HOOK) => stop_running_recorder(),
        _ => {}
    }
    let mut first_run = false;
    VelopackApp::build()
        .on_first_run(|version| {
            tracing::info!(%version, "first start after installing");
            first_run = true;
        })
        .run();
    first_run
}

fn stop_running_recorder() {
    if !ask_running_to_quit() {
        return;
    }
    match single_instance(INSTANCE, WAIT_FOR_QUIT) {
        Ok(Some(_stopped)) => tracing::info!("the running recorder quit"),
        Ok(None) => tracing::warn!("the running recorder did not quit in time"),
        Err(error) => tracing::warn!("cannot wait for the running recorder: {error}"),
    }
}

fn remove_everything_but_clips() {
    let (config, _) = config::load_or_default(&paths::config_file());
    let default_clips = paths::default_output_dir();
    let _ = paths::remove_user_data(&[&config.output_dir, &default_clips]);
    let installer_dir = paths::local_data_dir().join(INSTALLER_DIR);
    let _ = remove_later(&installer_logs(&installer_dir), &installer_dir);
}

/// The installer keeps writing its log after this hook, so it is removed later. The
/// setup log is shared by every app that uses the same installer, so it only goes when
/// no other such app is installed.
fn installer_logs(dir: &std::path::Path) -> Vec<PathBuf> {
    let own = format!("velopack_{APP_ID}");
    let mut logs = Vec::new();
    let mut others = false;
    for name in std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
    {
        if name.starts_with(&own) {
            logs.push(dir.join(name));
        } else if name.starts_with("velopack_") {
            others = true;
        }
    }
    logs.push(dir.join(format!("{own}.log")));
    if !others {
        logs.push(dir.join(SHARED_SETUP_LOG));
    }
    logs.sort();
    logs.dedup();
    logs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_shared_setup_log_while_other_apps_use_it() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join(format!("velopack_{APP_ID}.log"));
        let shared = dir.path().join(SHARED_SETUP_LOG);
        std::fs::write(&own, "").unwrap();
        std::fs::write(&shared, "").unwrap();
        assert_eq!(
            installer_logs(dir.path()),
            vec![shared.clone(), own.clone()]
        );

        std::fs::write(dir.path().join("velopack_Other.App.log"), "").unwrap();
        assert_eq!(installer_logs(dir.path()), vec![own]);
    }
}
