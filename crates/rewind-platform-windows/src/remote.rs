use std::cell::RefCell;
use std::io;
use std::time::Duration;

use rewind_core::status::RecorderStatus;
use rewind_core::update::version_from_code;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, PostMessageW, SMTO_ABORTIFHUNG,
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
const LISTENER_CLASS: PCWSTR = w!("RewindStatusListener");
const WM_STATUS_CHANGED: u32 = WM_APP + 1;
const ANSWER_WITHIN: Duration = Duration::from_millis(500);
/// Starting the installer can take a while, as a virus scanner may check it first.
const INSTALL_WITHIN: Duration = Duration::from_secs(10);

type Handler = Box<dyn FnMut() + Send>;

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

pub(crate) fn announce_status() {
    let mut last = None;
    while let Ok(window) = unsafe { FindWindowExW(None, last, LISTENER_CLASS, PCWSTR::null()) } {
        post(window, WM_STATUS_CHANGED, 0);
        last = Some(window);
    }
}

fn recorder() -> Option<HWND> {
    unsafe { FindWindowW(RECORDER_CLASS, PCWSTR::null()) }.ok()
}

fn post(window: HWND, message: u32, value: usize) -> bool {
    unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)) }.is_ok()
}

/// Hears from the recorder when its status changes.
pub struct StatusListener(MessageThread);

impl StatusListener {
    pub fn start(on_change: Handler) -> io::Result<Self> {
        MessageThread::start(
            "recorder-status",
            move || {
                let window = hidden_window(
                    LISTENER_CLASS,
                    window_proc,
                    WINDOW_EX_STYLE::default(),
                    WS_POPUP,
                )
                .map_err(|e| e.message())?;
                HANDLER.set(Some(on_change));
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
    if message == WM_STATUS_CHANGED {
        HANDLER.with_borrow_mut(|handler| {
            if let Some(on_change) = handler {
                on_change();
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn a_listener_hears_a_change() {
        let (heard, changes) = channel();
        let mut listener = StatusListener::start(Box::new(move || {
            let _ = heard.send(());
        }))
        .unwrap();
        announce_status();
        changes.recv_timeout(Duration::from_secs(5)).unwrap();
        listener.stop();
    }
}
