use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows::core::PCWSTR;

const EXECUTE_HANDLER: i32 = 1;
const REPORT_LIMIT: Duration = Duration::from_secs(5);
const MOST_CALLS: usize = 62;

static ON_FATAL: OnceLock<fn(String, String)> = OnceLock::new();

/// `handler` gets what happened and the calls that led to it.
pub fn on_fatal_exception(handler: fn(String, String)) {
    if ON_FATAL.set(handler).is_ok() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }
}

/// The calls that led to this one, as places in the programs they are in.
pub fn calls() -> String {
    describe(&capture())
}

unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    let record = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) };
    let code = record.map_or(0, |r| r.ExceptionCode.0);
    let address = record.map_or(0, |r| r.ExceptionAddress as usize);
    let calls = capture();
    if let Some(handler) = ON_FATAL.get().copied() {
        let (done, finished) = channel();
        // The stack of this thread may be full.
        let reporter = std::thread::Builder::new().spawn(move || {
            handler(
                format!("unhandled exception 0x{code:08X} at {}", place(address)),
                describe(&calls),
            );
            let _ = done.send(());
        });
        if reporter.is_ok() {
            let _ = finished.recv_timeout(REPORT_LIMIT);
        }
    }
    EXECUTE_HANDLER
}

fn capture() -> [usize; MOST_CALLS] {
    let mut calls = [0_usize; MOST_CALLS];
    let first = calls.as_mut_ptr().cast::<*mut c_void>();
    let room = unsafe { std::slice::from_raw_parts_mut(first, MOST_CALLS) };
    unsafe { RtlCaptureStackBackTrace(0, room, None) };
    calls
}

fn describe(calls: &[usize]) -> String {
    let places: Vec<_> = calls
        .iter()
        .take_while(|&&call| call != 0)
        .map(|&call| place(call))
        .collect();
    places.join("\n")
}

fn place(address: usize) -> String {
    let mut module = HMODULE::default();
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(address as *const u16),
            &mut module,
        )
    };
    if found.is_err() {
        return format!("0x{address:X}");
    }
    let mut path = [0_u16; 512];
    let length = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    let path = PathBuf::from(String::from_utf16_lossy(&path[..length]));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}+0x{:X}", address.wrapping_sub(module.0 as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_name_the_program_they_are_in() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        let calls = calls();
        assert!(calls.lines().count() > 3);
        assert!(
            calls
                .lines()
                .next()
                .unwrap()
                .starts_with(&format!("{name}+0x"))
        );
        assert_eq!(place(1), "0x1");
    }
}
