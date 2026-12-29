mod catalog;
mod open;
mod process;

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};

use rewind_core::games::{FocusedGame, Game, GameRules, GameSource, PathKey, Signals, identify};
use rewind_core::platform::{GameDetector, ProcessId, WindowId};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, IsWindow, KillTimer, SetTimer,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use crate::capture::monitor_id;
use crate::elevation::process_runs_as_admin;
use crate::win::MessageThread;
use catalog::Catalog;

pub use open::{Program, open_programs};

#[derive(Debug, thiserror::Error)]
#[error("cannot follow the foreground window: {0}")]
pub struct GameDetectorError(String);

pub struct WinGameDetector {
    shared: Arc<Shared>,
    thread: Option<MessageThread>,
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
        let mut last: Option<Option<FocusedGame>> = None;
        let mut monitor = 0;
        let check = move |moment| {
            let known = last.as_ref().and_then(Option::as_ref);
            let same = known.filter(|game| game.window == foreground());
            let game = if let (Moment::Tick, Some(game)) = (moment, same) {
                let on = monitor_of(game.window);
                if on.0 as isize == monitor {
                    return;
                }
                monitor = on.0 as isize;
                Some(FocusedGame {
                    monitor: monitor_id(on),
                    ..game.clone()
                })
            } else {
                monitor = monitor_of(foreground()).0 as isize;
                shared
                    .focused()
                    .filter(|found| counts(moment, found.game.source))
            };
            if last.as_ref() != Some(&game) {
                last = Some(game.clone());
                on_change(game);
            }
        };
        let thread = watch(Box::new(check)).map_err(GameDetectorError)?;
        self.thread = Some(thread);
        Ok(())
    }

    fn current(&self) -> Option<FocusedGame> {
        self.shared.focused()
    }

    fn stop(&mut self) {
        self.thread = None;
    }
}

/// Whether a window is still open, also when it is minimized or behind others.
pub fn window_exists(window: WindowId) -> bool {
    unsafe { IsWindow(Some(HWND(window.0 as *mut _))) }.as_bool()
}

const SHELL_APPS: [&str; 6] = [
    "explorer.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "textinputhost.exe",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    FocusChanged,
    Tick,
}

type Check = Box<dyn FnMut(Moment) + Send>;

/// A game that is still opening can be missed when it gets the focus, so look again now and then.
const LOOK_AGAIN_MS: u32 = 2000;

thread_local! {
    static CHECK: RefCell<Option<Check>> = const { RefCell::new(None) };
}

/// A video that goes full screen while its window keeps the focus is not a game that was missed.
fn counts(moment: Moment, source: GameSource) -> bool {
    moment == Moment::FocusChanged || source != GameSource::Fullscreen
}

fn watch(check: Check) -> Result<MessageThread, String> {
    MessageThread::start(
        "game-detector",
        move || {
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
                return Err("cannot watch the foreground window".to_owned());
            }
            let timer = unsafe { SetTimer(None, 0, LOOK_AGAIN_MS, Some(on_tick)) };
            if timer == 0 {
                tracing::warn!("games are only looked for when the focus changes");
            }
            CHECK.set(Some(check));
            Ok((hook, timer))
        },
        |_| run_check(Moment::FocusChanged),
        |(hook, timer)| {
            let _ = unsafe { KillTimer(None, timer) };
            let _ = unsafe { UnhookWinEvent(hook) };
            CHECK.set(None);
        },
    )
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
    run_check(Moment::FocusChanged);
}

unsafe extern "system" fn on_tick(_: HWND, _: u32, _: usize, _: u32) {
    run_check(Moment::Tick);
}

fn run_check(moment: Moment) {
    CHECK.with(|check| {
        if let Ok(mut check) = check.try_borrow_mut()
            && let Some(check) = check.as_mut()
        {
            check(moment);
        }
    });
}

fn foreground() -> WindowId {
    WindowId(unsafe { GetForegroundWindow() }.0 as isize)
}

fn monitor_of(window: WindowId) -> HMONITOR {
    unsafe { MonitorFromWindow(HWND(window.0 as *mut _), MONITOR_DEFAULTTONEAREST) }
}

impl Shared {
    fn focused(&self) -> Option<FocusedGame> {
        let window = unsafe { GetForegroundWindow() };
        if window.is_invalid() {
            return None;
        }
        let (game, pid) = self.game_of(window)?;
        let window = WindowId(window.0 as isize);
        Some(FocusedGame {
            game,
            monitor: monitor_id(monitor_of(window)),
            runs_as_admin: process_runs_as_admin(pid).unwrap_or(false),
            window,
            process: ProcessId(pid),
        })
    }

    fn game_of(&self, window: HWND) -> Option<(Game, u32)> {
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
            identify(
                &exe,
                signals,
                &catalog.launchers,
                &catalog.programs,
                &self.rules,
                || process::description(&exe),
            )
        };
        let game = identify_now(&catalog);
        let only_fullscreen = game
            .as_ref()
            .is_some_and(|g| g.source == GameSource::Fullscreen);
        if only_fullscreen && catalog.reload_if_stale() {
            return identify_now(&catalog).map(|game| (game, pid));
        }
        game.map(|game| (game, pid))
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

    #[test]
    fn a_full_screen_program_only_counts_when_it_gets_the_focus() {
        assert!(counts(Moment::FocusChanged, GameSource::Fullscreen));
        assert!(!counts(Moment::Tick, GameSource::Fullscreen));
        assert!(counts(Moment::Tick, GameSource::WindowsGameList));
    }

    #[test]
    fn looks_again_without_a_focus_change() {
        let (sender, moments) = channel();
        let mut thread = watch(Box::new(move |moment| {
            let _ = sender.send(moment);
        }))
        .unwrap();
        let wait = std::time::Duration::from_secs(5);
        assert_eq!(moments.recv_timeout(wait), Ok(Moment::FocusChanged));
        assert!(std::iter::from_fn(|| moments.recv_timeout(wait).ok()).any(|m| m == Moment::Tick));
        thread.stop();
        assert!(moments.iter().count() < 10);
    }
}
