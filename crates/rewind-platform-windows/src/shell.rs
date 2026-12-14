use std::io;
use std::path::Path;

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

const SHELL_ERROR_LIMIT: isize = 32;

/// Opens a folder in Explorer, creating it first so a fresh install opens an empty folder.
pub fn open_folder(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= SHELL_ERROR_LIMIT {
        return Err(io::Error::other(format!(
            "cannot open {} (shell error {})",
            path.display(),
            result.0 as isize
        )));
    }
    Ok(())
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

    fn tempfile_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rewind-shell-test-{}", std::process::id()))
    }
}
