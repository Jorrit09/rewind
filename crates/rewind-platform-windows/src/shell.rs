use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use rewind_core::status::APP_EXE;

use crate::com::Apartment;
use crate::elevation::running_as_admin;
use crate::remote::show_app_settings;

const SHELL_ERROR_LIMIT: isize = 32;
const NOTEPAD: &str = "notepad.exe";
const EXPLORER: &str = "explorer.exe";
const APP_STARTS_WITHIN: Duration = Duration::from_secs(20);
const CHECK_APP_EVERY: Duration = Duration::from_millis(50);

/// Opens a folder in Explorer, creating it first so a fresh install opens an empty folder.
pub fn open_folder(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    shell_open(&HSTRING::from(path), None).map_err(|code| cannot_open(path, code))
}

/// Opens the folder a file is in, with the file selected.
pub fn show_in_folder(file: &Path) -> io::Result<()> {
    let _com = Apartment::single_threaded()?;
    let item = unsafe { ILCreateFromPathW(&HSTRING::from(std::path::absolute(file)?.as_path())) };
    if item.is_null() {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    }
    let shown = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
    unsafe { ILFree(Some(item)) };
    Ok(shown?)
}

/// Opens a file in the app Windows has for it, or in Notepad when there is none.
fn open_file(path: &Path) -> io::Result<()> {
    let file = HSTRING::from(path);
    shell_open(&file, None)
        .or_else(|_| shell_open(&HSTRING::from(NOTEPAD), Some(&quoted(path))))
        .map_err(|code| cannot_open(path, code))
}

/// Opens a web address in the default browser.
pub fn open_link(address: &str) -> io::Result<()> {
    shell_open(&HSTRING::from(address), None).map_err(|code| cannot_open(Path::new(address), code))
}

/// Opens the app that is next to this program. From a recorder with admin rights it goes
/// through Explorer, so the app itself runs without them.
pub fn open_app() -> io::Result<()> {
    let app = std::env::current_exe()?.with_file_name(APP_EXE);
    if !app.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", app.display()),
        ));
    }
    let opened = if running_as_admin() {
        shell_open(&HSTRING::from(EXPLORER), Some(&quoted(&app)))
    } else {
        shell_open(&HSTRING::from(app.as_path()), None)
    };
    opened.map_err(|code| cannot_open(&app, code))
}

/// Opens the settings in the app. An app that still has to start is told once it listens,
/// as Explorer cannot pass it an argument.
pub fn open_app_settings() -> io::Result<()> {
    if show_app_settings() {
        return Ok(());
    }
    open_app()?;
    thread::Builder::new()
        .name("open-settings".to_owned())
        .spawn(|| {
            let started = Instant::now();
            while !show_app_settings() {
                if started.elapsed() > APP_STARTS_WITHIN {
                    tracing::warn!("the app did not start, so its settings did not open");
                    return;
                }
                thread::sleep(CHECK_APP_EVERY);
            }
        })
        .map(drop)
}

/// Opens the settings file, writing the defaults first when there is none yet.
pub fn open_settings_file(file: &Path) -> Result<(), String> {
    rewind_core::config::create_if_missing(file).map_err(|e| e.to_string())?;
    open_file(file).map_err(|e| e.to_string())
}

fn shell_open(target: &HSTRING, arguments: Option<&HSTRING>) -> Result<(), isize> {
    let arguments = arguments.map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr()));
    let result = unsafe { ShellExecuteW(None, w!("open"), target, arguments, None, SW_SHOWNORMAL) };
    let code = result.0 as isize;
    if code <= SHELL_ERROR_LIMIT {
        return Err(code);
    }
    Ok(())
}

fn quoted(path: &Path) -> HSTRING {
    HSTRING::from(format!("\"{}\"", path.display()))
}

fn cannot_open(path: &Path, code: isize) -> io::Error {
    io::Error::other(format!(
        "cannot open {} (shell error {code})",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_cannot_be_a_folder_fails() {
        let file = tempfile_path();
        std::fs::write(&file, b"").unwrap();
        assert!(open_folder(&file.join("inside")).is_err());
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn a_missing_file_cannot_be_shown() {
        assert!(show_in_folder(&tempfile_path().join("gone.mp4")).is_err());
    }

    fn tempfile_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rewind-shell-test-{}", std::process::id()))
    }
}
