use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
};
use windows::core::BOOL;

const CLOSE_GRACE: Duration = Duration::from_millis(4_500);

static ON_STOP: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static STOPPING: AtomicBool = AtomicBool::new(false);
static FINISHED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Calls `on_stop` once on Ctrl+C, Ctrl+Break or when the console closes. A second Ctrl+C ends the
/// process. Call [`console_stop_finished`] once stopped: closing the console waits for it a few seconds.
pub fn on_console_stop(on_stop: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    ON_STOP
        .set(Box::new(on_stop))
        .map_err(|_| io::Error::other("a console stop handler is already set"))?;
    unsafe { SetConsoleCtrlHandler(Some(handler), true) }.map_err(io::Error::from)
}

pub fn console_stop_finished() {
    let (done, wake) = &FINISHED;
    if let Ok(mut done) = done.lock() {
        *done = true;
        wake.notify_all();
    }
}

unsafe extern "system" fn handler(event: u32) -> BOOL {
    let Some(on_stop) = ON_STOP.get() else {
        return false.into();
    };
    if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT)
        || STOPPING.swap(true, Ordering::SeqCst)
    {
        return false.into();
    }
    on_stop();
    if event == CTRL_CLOSE_EVENT {
        let (done, wake) = &FINISHED;
        if let Ok(done) = done.lock() {
            let _ = wake.wait_timeout_while(done, CLOSE_GRACE, |done| !*done);
        }
    }
    true.into()
}
