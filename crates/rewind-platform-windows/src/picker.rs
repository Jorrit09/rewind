use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, NO_ERROR};
use windows::Win32::NetworkManagement::WNet::{
    UNIVERSAL_NAME_INFO_LEVEL, UNIVERSAL_NAME_INFOW, WNetGetUniversalNameW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{HRESULT, HSTRING, w};

use crate::activity::own_window_in_front;
use crate::com::Apartment;

const NETWORK_PATH_ROOM: usize = 4096;

/// Lets the user choose a folder, starting in `start`. `None` when they cancel.
pub fn pick_folder(start: &Path) -> io::Result<Option<PathBuf>> {
    let picked = pick(FOS_PICKFOLDERS, |dialog| {
        if let Ok(folder) =
            unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) }
        {
            unsafe { dialog.SetFolder(&folder) }?;
        }
        Ok(())
    })?;
    Ok(picked.map(|folder| network_path(&folder).unwrap_or(folder)))
}

/// The full address of a folder on a network drive. Its drive letter does not exist for a
/// recorder that runs as administrator.
fn network_path(folder: &Path) -> Option<PathBuf> {
    let mut buffer = vec![0u64; NETWORK_PATH_ROOM];
    let mut size = u32::try_from(size_of_val(buffer.as_slice())).ok()?;
    let found = unsafe {
        WNetGetUniversalNameW(
            &HSTRING::from(folder),
            UNIVERSAL_NAME_INFO_LEVEL,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if found != NO_ERROR {
        return None;
    }
    let info = unsafe { &*buffer.as_ptr().cast::<UNIVERSAL_NAME_INFOW>() };
    unsafe { info.lpUniversalName.to_string() }
        .ok()
        .map(PathBuf::from)
}

/// Lets the user choose a program. A shortcut gives the program it starts.
pub fn pick_program() -> io::Result<Option<PathBuf>> {
    pick(FOS_FILEMUSTEXIST, |dialog| {
        let programs = COMDLG_FILTERSPEC {
            pszName: w!("*.exe"),
            pszSpec: w!("*.exe;*.lnk"),
        };
        unsafe { dialog.SetFileTypes(&[programs]) }
    })
}

/// Shows the dialog on this thread and in front of the window that asked for it.
fn pick(
    options: FILEOPENDIALOGOPTIONS,
    prepare: impl FnOnce(&IFileOpenDialog) -> windows::core::Result<()>,
) -> io::Result<Option<PathBuf>> {
    let _com = Apartment::single_threaded()?;
    let owner: Option<HWND> = own_window_in_front().then(|| unsafe { GetForegroundWindow() });
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog
            .SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | options)?;
        prepare(&dialog)?;
        match dialog.Show(owner) {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None);
            }
            result => result?,
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        path.map(|path| Some(PathBuf::from(path)))
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_on_this_pc_keeps_its_path() {
        assert_eq!(network_path(&std::env::temp_dir()), None);
    }
}
