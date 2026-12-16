use std::cell::RefCell;
use std::io;
use std::time::Duration;

use rewind_core::platform::SystemEvent;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PBT_APMRESUMEAUTOMATIC, RegisterClassW,
    WINDOW_EX_STYLE, WM_ENDSESSION, WM_POWERBROADCAST, WM_QUERYENDSESSION, WNDCLASSW,
    WS_OVERLAPPED,
};
use windows::core::{HSTRING, w};

use crate::shutdown::wait_until_finished;
use crate::win::MessageThread;

const ENDING_GRACE: Duration = Duration::from_secs(30);

type Handler = Box<dyn FnMut(SystemEvent) + Send>;

thread_local! {
    static HANDLER: RefCell<Option<(Handler, HSTRING)>> = const { RefCell::new(None) };
}

pub struct SystemEvents(MessageThread);

impl SystemEvents {
    pub fn start(ending_reason: &str, on_event: Handler) -> io::Result<Self> {
        let reason = HSTRING::from(ending_reason);
        MessageThread::start(
            "system-events",
            move || {
                let window = create_window().map_err(|e| e.message())?;
                HANDLER.set(Some((on_event, reason)));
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

fn create_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = w!("RewindSystemEvents");
    let description = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: class,
        ..Default::default()
    };
    unsafe { RegisterClassW(&description) };
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Rewind"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn emit(event: SystemEvent) -> Option<HSTRING> {
    HANDLER.with(|handler| {
        let mut handler = handler.try_borrow_mut().ok()?;
        let (on_event, reason) = handler.as_mut()?;
        on_event(event);
        Some(reason.clone())
    })
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_POWERBROADCAST => {
            if wparam.0 == PBT_APMRESUMEAUTOMATIC as usize {
                let _ = emit(SystemEvent::Resumed);
            }
            LRESULT(1)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if wparam.0 != 0 => {
            if let Some(reason) = emit(SystemEvent::Ending) {
                let _ = unsafe { ShutdownBlockReasonCreate(window, &reason) };
                wait_until_finished(ENDING_GRACE);
                let _ = unsafe { ShutdownBlockReasonDestroy(window) };
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_and_stops() {
        let mut events = SystemEvents::start("test", Box::new(|_| {})).unwrap();
        events.stop();
    }
}
