use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rewind_core::autostart::OPEN_APP_ARG;
use rewind_core::update::next_check;
use velopack::sources::GithubSource;
use velopack::{Error, UpdateCheck, UpdateInfo, UpdateManager};

const RELEASES: &str = "https://github.com/Jorrit09/rewind";
const WAIT_FOR_GAME: Duration = Duration::from_secs(60);

/// Looks for new releases on GitHub, the only network traffic of Rewind, and downloads
/// one when no game is in focus. Velopack installs it the next time Rewind starts, or when
/// the app asks for it.
#[derive(Clone, Default)]
pub struct Updates {
    enabled: Arc<AtomicBool>,
    game_in_focus: Arc<AtomicBool>,
    ready: Arc<Mutex<Option<String>>>,
    installing: Arc<AtomicBool>,
}

impl Updates {
    pub fn start(enabled: bool) -> Self {
        let updates = Self::default();
        updates.set_enabled(enabled);
        let worker = updates.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("updates".to_owned())
            .spawn(move || worker.run())
        {
            tracing::warn!("cannot start the update thread: {error}");
        }
        updates
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_game_in_focus(&self, in_focus: bool) {
        self.game_in_focus.store(in_focus, Ordering::Relaxed);
    }

    pub fn ready(&self) -> Option<String> {
        self.ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Starts the installer, which waits for Rewind to quit and starts the new version
    /// with the app open.
    pub fn install(&self) -> bool {
        if self.installing.swap(true, Ordering::Relaxed) {
            return true;
        }
        let started = start_installer()
            .inspect_err(|error| tracing::warn!("cannot install the update: {error}"))
            .is_ok();
        self.installing.store(started, Ordering::Relaxed);
        started
    }

    fn run(&self) {
        let manager = match manager() {
            Ok(manager) => manager,
            Err(error) => {
                tracing::info!("not installed, so no update checks: {error}");
                return;
            }
        };
        if let Some(pending) = manager.get_update_pending_restart() {
            self.mark_ready(pending.Version);
            return;
        }
        let mut first = true;
        loop {
            std::thread::sleep(next_check(first, spread()));
            first = false;
            if !self.enabled.load(Ordering::Relaxed) {
                continue;
            }
            match manager.check_for_updates() {
                Ok(UpdateCheck::UpdateAvailable(update)) => {
                    if self.download(&manager, &update) {
                        return;
                    }
                }
                Ok(_) => tracing::debug!("Rewind is up to date"),
                Err(error) => tracing::info!("cannot check for updates: {error}"),
            }
        }
    }

    fn download(&self, manager: &UpdateManager, update: &UpdateInfo) -> bool {
        let version = &update.TargetFullRelease.Version;
        tracing::info!(%version, "a new version is available");
        while self.game_in_focus.load(Ordering::Relaxed) {
            std::thread::sleep(WAIT_FOR_GAME);
        }
        if !self.enabled.load(Ordering::Relaxed) {
            return false;
        }
        match manager.download_updates(update, None) {
            Ok(()) => {
                self.mark_ready(version.clone());
                true
            }
            Err(error) => {
                tracing::info!(%version, "cannot download the update: {error}");
                false
            }
        }
    }

    fn mark_ready(&self, version: String) {
        tracing::info!(%version, "update downloaded, it installs the next time Rewind starts");
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(version);
    }
}

fn manager() -> Result<UpdateManager, Error> {
    UpdateManager::new(GithubSource::new(RELEASES, None, false), None, None)
}

fn start_installer() -> Result<(), Error> {
    let manager = manager()?;
    let update = manager
        .get_update_pending_restart()
        .ok_or_else(|| Error::Other("no update is downloaded".to_owned()))?;
    tracing::info!(version = %update.Version, "installing the update");
    manager.wait_exit_then_apply_updates(update, true, true, [OPEN_APP_ARG])
}

fn spread() -> f64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    f64::from(nanos) / 1e9
}
