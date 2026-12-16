use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, GetWindowThreadProcessId};
use windows::core::{HSTRING, PWSTR};

use crate::win::{OwnedHandle, wide_to_string};

pub(super) fn fills_monitor(window: HWND) -> bool {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(window, &mut rect) }.is_err() {
        return false;
    }
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..Default::default()
    };
    if monitor.is_invalid() || !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }
    let screen = info.rcMonitor;
    rect.left <= screen.left
        && rect.top <= screen.top
        && rect.right >= screen.right
        && rect.bottom >= screen.bottom
}

pub(super) fn window_process(window: HWND) -> Option<u32> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

pub(super) fn process_exe(pid: u32) -> Option<PathBuf> {
    full_path(pid).or_else(|| file_name(pid))
}

fn full_path(pid: u32) -> Option<PathBuf> {
    let handle =
        OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    [1024usize, 32_768].into_iter().find_map(|size| {
        let mut buffer = vec![0u16; size];
        let mut len = u32::try_from(size).ok()?;
        unsafe {
            QueryFullProcessImageNameW(
                handle.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        let len = usize::try_from(len).ok()?;
        Some(std::ffi::OsString::from_wide(&buffer[..len]).into())
    })
}

fn file_name(pid: u32) -> Option<PathBuf> {
    let snapshot = OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).ok()?,
        ..Default::default()
    };
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while more {
        if entry.th32ProcessID == pid {
            return Some(wide_to_string(&entry.szExeFile).into());
        }
        more = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    None
}

pub(super) fn description(exe: &Path) -> Option<String> {
    let file = HSTRING::from(exe.as_os_str());
    let size = unsafe { GetFileVersionInfoSizeW(&file, None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; usize::try_from(size).ok()?];
    unsafe { GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()) }.ok()?;

    let mut languages = vec![(0x0409, 0x04b0), (0x0409, 0x04e4)];
    if let Some(bytes) = query(
        &mut data,
        &HSTRING::from("\\VarFileInfo\\Translation"),
        Unit::Bytes,
    ) {
        let words = wide(bytes);
        let found: Vec<(u16, u16)> = words
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[language, codepage]| (language, codepage))
            .collect();
        languages.splice(0..0, found);
    }
    languages.into_iter().find_map(|(language, codepage)| {
        let path = format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription");
        let bytes = query(&mut data, &HSTRING::from(path), Unit::WideChars)?;
        let text = wide_to_string(&wide(bytes));
        (!text.trim().is_empty()).then_some(text)
    })
}

fn wide(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect()
}

enum Unit {
    Bytes,
    WideChars,
}

fn query<'a>(data: &'a mut [u8], path: &HSTRING, unit: Unit) -> Option<&'a [u8]> {
    let mut pointer: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let found = unsafe { VerQueryValueW(data.as_mut_ptr().cast(), path, &mut pointer, &mut len) };
    if !found.as_bool() || pointer.is_null() || len == 0 {
        return None;
    }
    let start = (pointer as usize).checked_sub(data.as_ptr() as usize)?;
    let len = usize::try_from(len).ok()?;
    let bytes = match unit {
        Unit::Bytes => len,
        Unit::WideChars => len.checked_mul(2)?,
    };
    data.get(start..start.checked_add(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_our_own_process() {
        let exe = process_exe(std::process::id()).unwrap();
        assert_eq!(exe, std::env::current_exe().unwrap());
        assert!(file_name(std::process::id()).is_some());
        assert_eq!(process_exe(u32::MAX), None);
    }

    #[test]
    fn the_desktop_fills_its_monitor() {
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        assert!(fills_monitor(unsafe { GetDesktopWindow() }));
        assert!(!fills_monitor(HWND::default()));
    }

    #[test]
    fn reads_the_description_of_a_system_program() {
        let notepad = Path::new("C:\\Windows\\System32\\notepad.exe");
        if notepad.exists() {
            assert!(description(notepad).is_some_and(|d| !d.is_empty()));
        }
        assert_eq!(description(Path::new("C:\\does\\not\\exist.exe")), None);
    }
}
