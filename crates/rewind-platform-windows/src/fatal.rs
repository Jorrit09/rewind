use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;

use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

const EXECUTE_HANDLER: i32 = 1;
const REPORT_LIMIT: Duration = Duration::from_secs(5);

static ON_FATAL: OnceLock<fn(String)> = OnceLock::new();

pub fn on_fatal_exception(handler: fn(String)) {
    if ON_FATAL.set(handler).is_ok() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }
}

unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    let record = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) };
    let code = record.map_or(0, |r| r.ExceptionCode.0);
    let address = record.map_or(0, |r| r.ExceptionAddress as usize);
    let base = unsafe { GetModuleHandleW(None) }.map_or(0, |m| m.0 as usize);
    if let Some(handler) = ON_FATAL.get().copied() {
        let (done, finished) = channel();
        let reporter = std::thread::Builder::new().spawn(move || {
            handler(format!(
                "unhandled exception 0x{code:08X} at exe+0x{:X}",
                address.wrapping_sub(base)
            ));
            let _ = done.send(());
        });
        if reporter.is_ok() {
            let _ = finished.recv_timeout(REPORT_LIMIT);
        }
    }
    EXECUTE_HANDLER
}
