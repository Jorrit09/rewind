use std::path::{Path, PathBuf};

use rewind_core::games::{PathKey, name_from_exe};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use super::{SHELL_APPS, process};

/// Shows the windows of all Store apps, so it does not stand for one program.
const STORE_APPS: &str = "applicationframehost.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub exe: PathBuf,
    pub name: String,
}

impl Program {
    /// The program with the name it gives itself, or one made from its file name.
    pub fn new(exe: PathBuf) -> Self {
        let name = process::description(&exe)
            .map(|name| name.trim().to_owned())
            .unwrap_or_else(|| name_from_exe(&exe.to_string_lossy()));
        Self { exe, name }
    }
}

/// The other programs that have a window open, the one used last first.
pub fn open_programs() -> Vec<Program> {
    let mut windows: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(collect), LPARAM((&raw mut windows) as isize)) };
    let mut seen: Vec<PathKey> = Vec::new();
    windows
        .into_iter()
        .filter_map(process::window_process)
        .filter(|pid| *pid != std::process::id())
        .filter_map(process::process_exe)
        .filter(|exe| {
            let key = PathKey::new(Path::new(exe.file_name().unwrap_or_default()));
            let file = key.file_name();
            let listed = !file.is_empty()
                && file != STORE_APPS
                && !SHELL_APPS.contains(&file)
                && !seen.contains(&key);
            if listed {
                seen.push(key);
            }
            listed
        })
        .map(Program::new)
        .collect()
}

unsafe extern "system" fn collect(window: HWND, windows: LPARAM) -> BOOL {
    if on_taskbar(window) {
        unsafe { &mut *(windows.0 as *mut Vec<HWND>) }.push(window);
    }
    true.into()
}

fn on_taskbar(window: HWND) -> bool {
    unsafe {
        IsWindowVisible(window).as_bool()
            && GetWindowTextLengthW(window) > 0
            && GetWindow(window, GW_OWNER).is_err()
            && GetWindowLongW(window, GWL_EXSTYLE).cast_unsigned() & WS_EX_TOOLWINDOW.0 == 0
            && !is_cloaked(window)
    }
}

/// Whether Windows hides the window, such as a suspended Store app or one on another desktop.
fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    let size = size_of::<u32>() as u32;
    let read =
        unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size) };
    read.is_ok() && cloaked != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_programs_are_listed_once_and_have_names() {
        let programs = open_programs();
        let mut files: Vec<_> = programs
            .iter()
            .map(|program| {
                assert!(!program.name.is_empty());
                let file = program.exe.file_name().unwrap_or_default();
                file.to_string_lossy().to_lowercase()
            })
            .collect();
        files.sort();
        let all = files.len();
        files.dedup();
        assert_eq!(files.len(), all);
        assert!(!files.contains(&"explorer.exe".to_owned()));
    }

    #[test]
    fn a_program_without_a_description_is_named_after_its_file() {
        let program = Program::new(PathBuf::from("C:\\Missing\\SpaceHaulers.exe"));
        assert_eq!(program.name, "Space Haulers");
    }
}
