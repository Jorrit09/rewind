use std::sync::mpsc::sync_channel;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_QUIT, WM_USER, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

pub(crate) struct OwnedHandle(pub HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// A window nobody sees, to receive messages on this thread.
pub(crate) fn hidden_window(
    class: PCWSTR,
    procedure: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    extended: WINDOW_EX_STYLE,
    style: WINDOW_STYLE,
) -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let description = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: instance.into(),
        lpszClassName: class,
        ..Default::default()
    };
    unsafe { RegisterClassW(&description) };
    unsafe {
        CreateWindowExW(
            extended,
            class,
            w!("Rewind"),
            style,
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

/// Creates this thread's message queue so messages posted to the returned id are never lost.
pub(crate) fn own_message_queue() -> u32 {
    let mut message = MSG::default();
    let _ = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
    unsafe { GetCurrentThreadId() }
}

pub(crate) fn quit_message_thread(thread_id: u32, thread: JoinHandle<()>) {
    if unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok() {
        let _ = thread.join();
    } else {
        tracing::warn!("a message thread did not accept the quit message");
    }
}

pub(crate) struct MessageThread(Option<(JoinHandle<()>, u32)>);

impl MessageThread {
    pub fn start<T>(
        name: &str,
        setup: impl FnOnce() -> Result<T, String> + Send + 'static,
        ready_to_run: impl FnOnce(&mut T) + Send + 'static,
        teardown: impl FnOnce(T) + Send + 'static,
    ) -> Result<Self, String> {
        let (ready, started) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let thread_id = own_message_queue();
                let mut state = match setup() {
                    Ok(state) => state,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(thread_id)).is_ok() {
                    ready_to_run(&mut state);
                    let mut message = MSG::default();
                    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                        unsafe { DispatchMessageW(&message) };
                    }
                }
                teardown(state);
            })
            .map_err(|e| e.to_string())?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Self(Some((thread, thread_id)))),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(format!("the {name} thread stopped"))
            }
        }
    }

    #[cfg(test)]
    pub fn id(&self) -> u32 {
        self.0.as_ref().map_or(0, |(_, id)| *id)
    }

    pub fn stop(&mut self) {
        if let Some((thread, thread_id)) = self.0.take() {
            quit_message_thread(thread_id, thread);
        }
    }
}

impl Drop for MessageThread {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_stop_at_the_first_nul() {
        let wide: Vec<u16> = "ABC\0DEF".encode_utf16().collect();
        assert_eq!(wide_to_string(&wide), "ABC");
        assert_eq!(wide_to_string(&[0x41, 0x42]), "AB");
        assert_eq!(wide_to_string(&[]), "");
    }

    #[test]
    fn a_message_thread_runs_and_quits() {
        let (done, finished) = std::sync::mpsc::channel();
        let mut thread = MessageThread::start(
            "test",
            || Ok(1),
            |state| *state += 1,
            move |state| done.send(state).unwrap(),
        )
        .unwrap();
        thread.stop();
        assert_eq!(finished.recv().unwrap(), 2);
        let failed = MessageThread::start("test", || Err::<(), _>("no".to_owned()), |_| {}, |_| {});
        assert_eq!(failed.err().as_deref(), Some("no"));
    }
}
