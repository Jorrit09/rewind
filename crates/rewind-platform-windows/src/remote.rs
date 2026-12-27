use std::cell::RefCell;
use std::io;
use std::time::Duration;

use rewind_core::status::RecorderStatus;
use rewind_core::update::version_from_code;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW,
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::win::{MessageThread, hidden_window};

/// The recorder's tray window, which answers the messages below.
pub(crate) const RECORDER_CLASS: PCWSTR = w!("RewindTray");
pub(crate) const WM_ASK_STATUS: u32 = WM_APP + 3;
pub(crate) const WM_SET_PAUSED: u32 = WM_APP + 4;
pub(crate) const WM_ASK_UPDATE: u32 = WM_APP + 5;
pub(crate) const WM_INSTALL_UPDATE: u32 = WM_APP + 6;
pub(crate) const WM_ASK_MONITOR: u32 = WM_APP + 7;
/// The app's hidden window, which hears from the recorder and from a second start.
const APP_CLASS: PCWSTR = w!("RewindApp");
const WM_STATUS_CHANGED: u32 = WM_APP + 1;
const WM_SHOW: u32 = WM_APP + 2;
const WM_SHOW_SETTINGS: u32 = WM_APP + 8;
const ANSWER_WITHIN: Duration = Duration::from_millis(500);
/// Starting the installer can take a while, as a virus scanner may check it first.
const INSTALL_WITHIN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMessage {
    RecorderChanged,
    Show,
    ShowSettings,
    Quit,
}

type Handler = Box<dyn FnMut(AppMessage) + Send>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

/// Asks a running Rewind to quit as its tray menu does, also when it runs as admin.
/// Returns false when no Rewind is running.
pub fn ask_running_to_quit() -> bool {
    recorder().is_some_and(|window| post(window, WM_CLOSE, 0))
}

/// What the running recorder is doing; none when it does not run or does not answer.
pub fn recorder_status() -> Option<RecorderStatus> {
    ask_status(recorder()?)
}

/// Pauses or resumes the running recorder, also when it runs as admin.
pub fn set_recorder_paused(paused: bool) -> bool {
    recorder().is_some_and(|window| post(window, WM_SET_PAUSED, usize::from(paused)))
}

/// The `MonitorId::code` of the monitor the running recorder records.
pub fn recorder_monitor() -> Option<u32> {
    ask_monitor(recorder()?)
}

/// Whether a window of the app is in front.
pub fn app_in_front() -> bool {
    let process = |window: HWND| {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
        process
    };
    let front = process(unsafe { GetForegroundWindow() });
    front != 0
        && unsafe { FindWindowW(APP_CLASS, PCWSTR::null()) }.is_ok_and(|app| process(app) == front)
}

/// The downloaded version that the running recorder can install.
pub fn recorder_update() -> Option<String> {
    ask_update(recorder()?)
}

/// Has the running recorder quit, install its update and start again. Waits until the
/// installer runs, and returns false when that failed.
pub fn install_recorder_update() -> bool {
    recorder().is_some_and(install_update)
}

pub(crate) fn ask_status(window: HWND) -> Option<RecorderStatus> {
    ask(window, WM_ASK_STATUS, ANSWER_WITHIN).and_then(RecorderStatus::from_code)
}

pub(crate) fn ask_monitor(window: HWND) -> Option<u32> {
    ask(window, WM_ASK_MONITOR, ANSWER_WITHIN)
        .and_then(|code| u32::try_from(code).ok())
        .filter(|code| *code != 0)
}

pub(crate) fn ask_update(window: HWND) -> Option<String> {
    ask(window, WM_ASK_UPDATE, ANSWER_WITHIN).and_then(|code| version_from_code(code as u64))
}

pub(crate) fn install_update(window: HWND) -> bool {
    ask(window, WM_INSTALL_UPDATE, INSTALL_WITHIN) == Some(1)
}

fn ask(window: HWND, message: u32, within: Duration) -> Option<usize> {
    let mut answer = 0;
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            within.as_millis() as u32,
            Some(&mut answer),
        )
    };
    (answered.0 != 0).then_some(answer)
}

/// Has the app look again at what the recorder does and at the settings.
pub fn announce_status() {
    tell_app(WM_STATUS_CHANGED);
}

/// Brings the running app to the front, for a second start of it.
pub fn show_running_app() -> bool {
    bring_up_app(WM_SHOW)
}

/// Brings the running app to the front with its settings open. Returns false when the app
/// is not running.
pub(crate) fn show_app_settings() -> bool {
    bring_up_app(WM_SHOW_SETTINGS)
}

fn bring_up_app(message: u32) -> bool {
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    tell_app(message)
}

/// Asks a running app to close. Returns false when none is running.
pub fn ask_app_to_quit() -> bool {
    tell_app(WM_CLOSE)
}

fn tell_app(message: u32) -> bool {
    let mut last = None;
    while let Ok(window) = unsafe { FindWindowExW(None, last, APP_CLASS, PCWSTR::null()) } {
        post(window, message, 0);
        last = Some(window);
    }
    last.is_some()
}

fn recorder() -> Option<HWND> {
    unsafe { FindWindowW(RECORDER_CLASS, PCWSTR::null()) }.ok()
}

fn post(window: HWND, message: u32, value: usize) -> bool {
    unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)) }.is_ok()
}

/// Hears from the recorder when its status changes, and when the app should show or close.
pub struct AppListener(MessageThread);

impl AppListener {
    pub fn start(on_message: Handler) -> io::Result<Self> {
        MessageThread::start(
            "app-messages",
            move || {
                let window =
                    hidden_window(APP_CLASS, window_proc, WINDOW_EX_STYLE::default(), WS_POPUP)
                        .map_err(|e| e.message())?;
                HANDLER.set(Some(on_message));
                Ok(window)
            },
            |_| {},
            |window| {
                let _ = unsafe { DestroyWindow(window) };
                HANDLER.set(None);
            },
        )
        .map(Self)
        .map_err(io::Error::other)
    }

    pub fn stop(&mut self) {
        self.0.stop();
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let heard = match message {
        WM_STATUS_CHANGED => AppMessage::RecorderChanged,
        WM_SHOW => AppMessage::Show,
        WM_SHOW_SETTINGS => AppMessage::ShowSettings,
        WM_CLOSE => AppMessage::Quit,
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    };
    HANDLER.with_borrow_mut(|handler| {
        if let Some(on_message) = handler {
            on_message(heard);
        }
    });
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn the_app_hears_every_message() {
        let (heard, messages) = channel();
        let mut listener = AppListener::start(Box::new(move |message| {
            let _ = heard.send(message);
        }))
        .unwrap();
        let mut window = unsafe { FindWindowExW(None, None, APP_CLASS, PCWSTR::null()) };
        while let Ok(found) = window {
            if unsafe { GetWindowThreadProcessId(found, Some(&mut 0)) } == listener.0.id() {
                break;
            }
            window = unsafe { FindWindowExW(None, Some(found), APP_CLASS, PCWSTR::null()) };
        }
        let window = window.unwrap();
        for (message, expected) in [
            (WM_STATUS_CHANGED, AppMessage::RecorderChanged),
            (WM_SHOW, AppMessage::Show),
            (WM_SHOW_SETTINGS, AppMessage::ShowSettings),
            (WM_CLOSE, AppMessage::Quit),
        ] {
            assert!(post(window, message, 0));
            while messages.recv_timeout(Duration::from_secs(5)).unwrap() != expected {}
        }
        listener.stop();
    }
}
