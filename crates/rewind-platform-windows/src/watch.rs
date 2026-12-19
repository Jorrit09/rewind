use std::io;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
use windows::core::HSTRING;

use crate::event::OwnedEvent;

const SETTLE: Duration = Duration::from_millis(300);

pub type ChangeHandler = Box<dyn FnMut() + Send>;

/// Calls the handler once a burst of changes in a file's folder has settled,
/// so an editor that writes a file in several steps causes one call.
pub struct FileWatch {
    stop: Arc<OwnedEvent>,
    thread: Option<JoinHandle<()>>,
}

struct Notification(HANDLE);

// A change notification handle can be waited on from any thread.
unsafe impl Send for Notification {}

impl Drop for Notification {
    fn drop(&mut self) {
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

impl FileWatch {
    pub fn start(file: &Path, mut on_change: ChangeHandler) -> io::Result<Self> {
        let folder = file
            .parent()
            .ok_or_else(|| io::Error::other(format!("{} has no folder", file.display())))?;
        let changes =
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        let notification =
            unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder), false, changes) }
                .map(Notification)
                .map_err(io::Error::other)?;
        let stop = Arc::new(OwnedEvent::new(true).map_err(io::Error::other)?);
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("file-watch".to_owned())
            .spawn(move || {
                let notification = notification;
                let handles = [stopped.handle(), notification.0];
                let mut pending = false;
                loop {
                    let timeout = if pending {
                        u32::try_from(SETTLE.as_millis()).unwrap_or(INFINITE)
                    } else {
                        INFINITE
                    };
                    let result = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
                    if result == WAIT_TIMEOUT {
                        pending = false;
                        on_change();
                    } else if result.0 == WAIT_OBJECT_0.0 + 1 {
                        pending = true;
                        if unsafe { FindNextChangeNotification(notification.0) }.is_err() {
                            tracing::warn!("stopped watching the settings file");
                            return;
                        }
                    } else {
                        return;
                    }
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stop.set();
            let _ = thread.join();
        }
    }
}

impl Drop for FileWatch {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn one_call_after_a_burst_of_writes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        let (changed, changes) = channel();
        let mut watch = FileWatch::start(
            &file,
            Box::new(move || {
                let _ = changed.send(());
            }),
        )
        .unwrap();
        for text in ["a", "ab", "abc"] {
            std::fs::write(&file, text).unwrap();
        }
        assert!(changes.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(changes.recv_timeout(SETTLE * 3).is_err());
        watch.stop();
        watch.stop();
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("missing").join("config.toml");
        assert!(FileWatch::start(&file, Box::new(|| {})).is_err());
    }
}
