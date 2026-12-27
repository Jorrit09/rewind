use std::io;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};
use windows::core::HSTRING;

use crate::win::wide_to_string;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    /// What this user may still write, which quotas can make less than what is empty.
    pub free: u64,
    pub total: u64,
}

/// The space on the drive that holds `path`, which need not exist yet.
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    let existing = existing_folder(path)?;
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

/// Whether files move between two folders without being copied. Neither need exist yet.
pub fn same_drive(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(volume(a)?.eq_ignore_ascii_case(&volume(b)?))
}

fn volume(path: &Path) -> io::Result<String> {
    let folder = HSTRING::from(existing_folder(path)?);
    let mut root = vec![0u16; folder.len() + 2];
    unsafe { GetVolumePathNameW(&folder, &mut root) }?;
    Ok(wide_to_string(&root))
}

fn existing_folder(path: &Path) -> io::Result<&Path> {
    path.ancestors()
        .find(|folder| folder.is_dir())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no drive for this folder"))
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

    #[test]
    fn folders_on_one_drive_are_told_from_other_places() {
        let temp = std::env::temp_dir();
        assert!(same_drive(&temp, &temp.join("rewind-not-made")).unwrap());
        assert!(same_drive(Path::new("Q:\\nothing\\here"), &temp).is_err());
    }
}
