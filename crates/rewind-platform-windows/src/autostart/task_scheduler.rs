use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::task;

use rewind_core::platform::Autostart;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, w};

const TASK_NAME: &str = "Rewind";
const SCHTASKS: &str = "schtasks.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, thiserror::Error)]
pub enum AutostartError {
    #[error("admin rights were not given")]
    Declined,
    #[error("the Task Scheduler failed with exit code {0}")]
    Failed(u32),
    #[error("cannot reach the Task Scheduler: {0}")]
    Io(#[from] io::Error),
    #[error("cannot ask for admin rights: {0}")]
    Elevation(windows::core::Error),
}

/// Starts Rewind at sign-in through a Task Scheduler task with the highest rights, so
/// the hotkey also reaches games that run as administrator.
pub struct TaskSchedulerAutostart;

impl Autostart for TaskSchedulerAutostart {
    type Error = AutostartError;

    fn registered(&self) -> Result<Option<PathBuf>, AutostartError> {
        let output = Command::new(SCHTASKS)
            .args(["/Query", "/TN", TASK_NAME, "/XML", "ONE"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(task::command(&from_console(&output.stdout)))
    }

    fn register(&self, program: &Path) -> Result<(), AutostartError> {
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let file = std::env::temp_dir().join(format!("rewind-task-{}.xml", std::process::id()));
        let utf16: Vec<u8> = std::iter::once(0xFEFF)
            .chain(task::definition(program, &user).encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&file, utf16)?;
        let created = run_elevated(&format!(
            "/Create /TN {TASK_NAME} /XML \"{}\" /F",
            file.display()
        ));
        let _ = std::fs::remove_file(&file);
        created
    }

    fn unregister(&self) -> Result<(), AutostartError> {
        run_elevated(&format!("/Delete /TN {TASK_NAME} /F"))
    }
}

/// Runs schtasks with admin rights, which shows the Windows admin prompt unless this
/// process already has them, and waits for it.
fn run_elevated(arguments: &str) -> Result<(), AutostartError> {
    let file = HSTRING::from(SCHTASKS);
    let parameters = HSTRING::from(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() {
            AutostartError::Declined
        } else {
            AutostartError::Elevation(error)
        });
    }
    let process = info.hProcess;
    let mut code = 0;
    let waited = unsafe { WaitForSingleObject(process, INFINITE) };
    let read = unsafe { GetExitCodeProcess(process, &mut code) };
    let _ = unsafe { CloseHandle(process) };
    read.map_err(AutostartError::Elevation)?;
    if waited.0 != 0 || code != 0 {
        return Err(AutostartError::Failed(code));
    }
    Ok(())
}

/// Console tools write in the OEM code page, whatever their output claims.
fn from_console(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let length = unsafe { MultiByteToWideChar(CP_OEMCP, flags, bytes, None) };
    let mut wide = vec![0; usize::try_from(length).unwrap_or(0)];
    let written = unsafe { MultiByteToWideChar(CP_OEMCP, flags, bytes, Some(&mut wide)) };
    wide.truncate(usize::try_from(written).unwrap_or(0));
    String::from_utf16_lossy(&wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_console_output() {
        assert_eq!(
            from_console(b"<Command>C:\\Rewind.exe</Command>"),
            "<Command>C:\\Rewind.exe</Command>"
        );
        assert_eq!(from_console(b""), "");
    }

    #[test]
    fn a_missing_task_is_not_registered() {
        let missing = Command::new(SCHTASKS)
            .args(["/Query", "/TN", "Rewind test task that does not exist"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(!missing.status.success());
    }
}
