use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rewind_core::autostart::{self, AutostartChange, StartMode};
use rewind_core::platform::Autostart;
use rewind_core::status::APP_INSTANCE;
use rewind_core::{config, paths, whats_new};
use rewind_platform_windows::{
    StartupListAutostart, TaskSchedulerAutostart, ask_app_to_quit, ask_running_to_quit,
    instance_running, remove_later, single_instance,
};
use velopack::VelopackApp;
use velopack::locator::{LocationContext, auto_locate_app_manifest};

use crate::INSTANCE;

pub const APP_ID: &str = "Rewind.App";
const UNINSTALL_HOOK: &str = "--veloapp-uninstall";
const UPDATE_HOOK: &str = "--veloapp-obsolete";
const WAIT_FOR_QUIT: Duration = Duration::from_secs(12);
const WAIT_FOR_APP: Duration = Duration::from_secs(3);
const WAIT_FOR_FILES: Duration = Duration::from_secs(5);
const RETRY_FILES: Duration = Duration::from_millis(100);
const INSTALLER_DIR: &str = "velopack";
const SHARED_SETUP_LOG: &str = "velopack.log";

static SYNCING: Mutex<()> = Mutex::new(());

pub fn is_uninstalling() -> bool {
    std::env::args().nth(1).as_deref() == Some(UNINSTALL_HOOK)
}

/// Handles the installer hooks, which exit the process, and reports whether this is
/// the first start after installing.
pub fn run_hooks() -> bool {
    match std::env::args().nth(1).as_deref() {
        Some(UNINSTALL_HOOK) => {
            stop_running();
            remove_everything_but_clips();
            remove_autostart();
        }
        Some(UPDATE_HOOK) => stop_running(),
        _ => {}
    }
    let mut first_run = false;
    VelopackApp::build()
        .set_auto_apply_on_startup(!instance_running(INSTANCE))
        .on_first_run(|version| {
            tracing::info!(%version, "first start after installing");
            first_run = true;
            let version = version.to_string();
            if let Err(error) = whats_new::mark_seen(&paths::seen_version_file(), &version) {
                tracing::warn!("cannot remember the installed version: {error}");
            }
        })
        .run();
    first_run
}

/// The installed recorder. Updates replace what is inside its folder but keep the path,
/// and a pending update is applied when it starts. `None` when this build is not
/// installed.
fn installed_program() -> Option<PathBuf> {
    let program = auto_locate_app_manifest(LocationContext::FromCurrentExe)
        .ok()?
        .get_main_exe_path();
    program.is_file().then_some(program)
}

/// Sets up how Rewind starts at sign-in, on its own thread because the admin prompt
/// waits for the user. One at a time, each with the settings as they are by then.
pub fn sync_autostart(may_ask: bool) {
    let spawned = thread::Builder::new()
        .name("autostart".to_owned())
        .spawn(move || {
            let _syncing = SYNCING.lock().unwrap_or_else(PoisonError::into_inner);
            let (config, _) = config::load_or_default(&paths::config_file());
            let mode = StartMode::from_settings(config.autostart, config.run_as_admin);
            let program = installed_program();
            let (admin, normal) = autostart::apply(
                &StartupListAutostart::new(),
                &TaskSchedulerAutostart,
                mode,
                program.as_deref(),
                may_ask,
            );
            match admin {
                Ok(AutostartChange::Registered) => {
                    tracing::info!("Rewind starts with admin rights")
                }
                Ok(AutostartChange::Unregistered) => {
                    tracing::info!("Rewind no longer starts with admin rights");
                }
                Ok(AutostartChange::Postponed) => tracing::info!(
                    "run-as-admin is on but not set up; turn it off and on to set it up"
                ),
                Ok(AutostartChange::Unchanged) => {}
                Err(error) => {
                    tracing::warn!("cannot set up starting with admin rights: {error}");
                    if mode == StartMode::Admin {
                        turn_off_run_as_admin();
                    }
                }
            }
            match normal {
                Ok(AutostartChange::Registered) => tracing::info!("Rewind starts when you sign in"),
                Ok(AutostartChange::Unregistered) => {
                    tracing::info!("Rewind no longer starts from the startup list");
                }
                Ok(_) => {}
                Err(error) => tracing::warn!("cannot change the startup list: {error}"),
            }
        });
    if let Err(error) = spawned {
        tracing::warn!("cannot start the autostart thread: {error}");
    }
}

/// Windows was not allowed to set it up, so the settings should not say it is on.
fn turn_off_run_as_admin() {
    let changed = config::change(&paths::config_file(), |config| config.run_as_admin = false);
    if let Err(error) = changed {
        tracing::warn!("cannot turn run-as-admin off: {error}");
    }
}

fn remove_autostart() {
    let _ = StartupListAutostart::new().unregister();
    let admin = TaskSchedulerAutostart;
    if let Ok(Some(_)) = admin.registered() {
        let _ = admin.unregister();
    }
}

fn stop_running() {
    if ask_app_to_quit() {
        wait_for_quit(APP_INSTANCE, WAIT_FOR_APP);
    }
    if ask_running_to_quit() {
        wait_for_quit(INSTANCE, WAIT_FOR_QUIT);
    }
}

fn wait_for_quit(instance: &str, wait: Duration) {
    match single_instance(instance, wait) {
        Ok(Some(_stopped)) => tracing::info!(instance, "quit"),
        Ok(None) => tracing::warn!(instance, "did not quit in time"),
        Err(error) => tracing::warn!(instance, "cannot wait until it quits: {error}"),
    }
}

fn remove_everything_but_clips() {
    let (config, _) = config::load_or_default(&paths::config_file());
    let default_clips = paths::default_output_dir();
    let keep = [config.output_dir.as_path(), default_clips.as_path()];
    // The installer may have just ended the app, which holds its files a moment longer.
    let give_up = Instant::now() + WAIT_FOR_FILES;
    while paths::remove_user_data(&keep).is_err() && Instant::now() < give_up {
        thread::sleep(RETRY_FILES);
    }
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
