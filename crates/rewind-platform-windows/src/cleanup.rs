use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DELAY_SECONDS: u32 = 5;

/// Deletes files a few seconds after this process and its caller have exited, then
/// removes `folder` if that left it empty. For files another program still writes to.
/// Runs from the temp folder so it holds no lock on a folder that is being removed.
pub fn remove_later(files: &[PathBuf], folder: &Path) -> io::Result<()> {
    Command::new("cmd.exe")
        .raw_arg(script(files, folder))
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

fn script(files: &[PathBuf], folder: &Path) -> String {
    let mut script = format!("/C choice /C Y /N /D Y /T {DELAY_SECONDS} >nul");
    for file in files {
        script.push_str(&format!(" & del /f /q \"{}\"", file.display()));
    }
    script.push_str(&format!(" & rmdir \"{}\" 2>nul", folder.display()));
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_every_path_and_removes_the_folder_last() {
        let files = [
            PathBuf::from(r"C:\A B\one.log"),
            PathBuf::from(r"C:\A B\two.log"),
        ];
        assert_eq!(
            script(&files, Path::new(r"C:\A B")),
            r#"/C choice /C Y /N /D Y /T 5 >nul & del /f /q "C:\A B\one.log" & del /f /q "C:\A B\two.log" & rmdir "C:\A B" 2>nul"#
        );
    }
}
