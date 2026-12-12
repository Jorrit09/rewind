mod catalog;
mod process;

use std::cell::RefCell;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use rewind_core::games::{FocusedGame, Game, GameRules, GameSource, PathKey, Signals, identify};
use rewind_core::platform::GameDetector;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetMessageW, MSG,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use crate::capture::monitor_id;
use crate::win::{own_message_queue, quit_message_thread};
use catalog::Catalog;

#[derive(Debug, thiserror::Error)]
#[error("cannot follow the foreground window: {0}")]
pub struct GameDetectorError(String);

pub struct WinGameDetector {
    shared: Arc<Shared>,
    thread: Option<(JoinHandle<()>, u32)>,
}

struct Shared {
    rules: GameRules,
    catalog: Mutex<Catalog>,
}

impl WinGameDetector {
    pub fn new(rules: GameRules) -> Self {
        Self {
            shared: Arc::new(Shared {
                rules,
                catalog: Mutex::new(Catalog::default()),
            }),
            thread: None,
        }
    }
}

impl GameDetector for WinGameDetector {
    type Error = GameDetectorError;

    fn start(
        &mut self,
        mut on_change: Box<dyn FnMut(Option<FocusedGame>) + Send>,
    ) -> Result<(), Self::Error> {
        self.stop();
        let shared = self.shared.clone();
        let (ready, started) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("game-detector".to_owned())
            .spawn(move || {
                let thread_id = own_message_queue();
                let hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        None,
                        Some(on_foreground),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                if hook.is_invalid() {
                    let _ = ready.send(Err(windows::core::Error::from_thread().message()));
                    return;
                }
                if ready.send(Ok(thread_id)).is_err() {
                    let _ = unsafe { UnhookWinEvent(hook) };
                    return;
                }
                let mut last: Option<Option<FocusedGame>> = None;
                let mut check = move || {
                    let game = shared.focused();
                    if last.as_ref() != Some(&game) {
                        last = Some(game.clone());
                        on_change(game);
                    }
                };
                check();
                HANDLER.set(Some(Box::new(check)));
                let mut message = MSG::default();
                while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                    unsafe { DispatchMessageW(&message) };
                }
                let _ = unsafe { UnhookWinEvent(hook) };
                HANDLER.set(None);
            })
            .map_err(|e| GameDetectorError(e.to_string()))?;
        match started.recv() {
            Ok(Ok(thread_id)) => {
                self.thread = Some((thread, thread_id));
                Ok(())
            }
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(GameDetectorError(message))
            }
            Err(_) => {
                let _ = thread.join();
                Err(GameDetectorError("the detector thread stopped".to_owned()))
            }
        }
    }

    fn current(&self) -> Option<FocusedGame> {
        self.shared.focused()
    }

    fn stop(&mut self) {
        if let Some((thread, thread_id)) = self.thread.take() {
            quit_message_thread(thread_id, thread);
        }
    }
}

impl Drop for WinGameDetector {
    fn drop(&mut self) {
        self.stop();
    }
}

const SHELL_APPS: [&str; 6] = [
    "explorer.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "textinputhost.exe",
];

thread_local! {
    static HANDLER: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn on_foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    HANDLER.with(|handler| {
        if let Ok(mut handler) = handler.try_borrow_mut()
            && let Some(check) = handler.as_mut()
        {
            check();
        }
    });
}

impl Shared {
    fn focused(&self) -> Option<FocusedGame> {
        let window = unsafe { GetForegroundWindow() };
        if window.is_invalid() {
            return None;
        }
        let game = self.game_of(window)?;
        let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
        Some(FocusedGame {
            game,
            monitor: monitor_id(monitor),
        })
    }

    fn game_of(&self, window: HWND) -> Option<Game> {
        let pid = process::window_process(window)?;
        if pid == std::process::id() {
            return None;
        }
        let exe = process::process_exe(pid)?;
        let name = PathKey::new(&exe);
        if SHELL_APPS.contains(&name.file_name()) {
            return None;
        }
        let fullscreen = matches!(
            unsafe { SHQueryUserNotificationState() },
            Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN)
        ) && process::fills_monitor(window);

        let mut catalog = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
        catalog.ensure_loaded();
        let identify_now = |catalog: &Catalog| {
            let signals = Signals {
                in_windows_game_list: catalog.windows_knows(&exe),
                fullscreen,
            };
            identify(&exe, signals, &catalog.launchers, &self.rules, || {
                process::description(&exe)
            })
        };
        let game = identify_now(&catalog);
        let only_fullscreen = game
            .as_ref()
            .is_some_and(|g| g.source == GameSource::Fullscreen);
        if only_fullscreen && catalog.reload_if_stale() {
            return identify_now(&catalog);
        }
        game
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn starts_reports_and_stops() {
        let mut detector = WinGameDetector::new(GameRules::default());
        let (sender, changes) = channel();
        detector
            .start(Box::new(move |game| {
                let _ = sender.send(game);
            }))
            .unwrap();
        assert!(
            changes
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok()
        );
        let _ = detector.current();
        detector.start(Box::new(|_| {})).unwrap();
        detector.stop();
        detector.stop();
    }
}
