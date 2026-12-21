use std::io;
use std::path::Path;

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    /// What this user may still write, which quotas can make less than what is empty.
    pub free: u64,
    pub total: u64,
}

/// The space on the drive that holds `path`, which need not exist yet.
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    let existing = path
        .ancestors()
        .find(|folder| folder.is_dir())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no drive for this folder"))?;
    let (mut free, mut total) = (0, 0);
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(existing),
            Some(&raw mut free),
            Some(&raw mut total),
            None,
        )
    }?;
    Ok(DiskSpace { free, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_does_not_exist_yet_uses_its_drive() {
        let temp = std::env::temp_dir();
        let space = disk_space(&temp.join("rewind-not-made").join("deeper")).unwrap();
        assert_eq!(space, disk_space(&temp).unwrap());
        assert!(space.total > 0 && space.free <= space.total);
    }

    #[test]
    fn a_drive_that_does_not_exist_is_an_error() {
        assert!(
            disk_space(Path::new(
                r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x"
            ))
            .is_err()
        );
    }
}
