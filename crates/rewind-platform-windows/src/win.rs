use std::thread::JoinHandle;

use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_QUIT, WM_USER,
};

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
    fn a_message_thread_quits() {
        let (ready, id) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = ready.send(own_message_queue());
            let mut message = MSG::default();
            while unsafe {
                windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut message, None, 0, 0)
            }
            .0 > 0
            {}
        });
        quit_message_thread(id.recv().unwrap(), thread);
    }
}
