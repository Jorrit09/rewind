use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NO_UI, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation,
    IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};

use crate::com::Apartment;

const CONTENT_PREFIX: &str = "$R";
const RECORD_PREFIX: &str = "$I";

/// A file in the Recycle Bin that can be put back where it was.
#[derive(Debug)]
pub struct Trashed {
    original: PathBuf,
    recycled: PathBuf,
}

/// Moves a file to the Recycle Bin. Fails and leaves the file alone when it cannot go there,
/// such as on a network drive, where Windows would delete it for good.
pub fn move_to_trash(file: &Path) -> io::Result<Trashed> {
    let original = std::path::absolute(file)?;
    let _com = Apartment::single_threaded()?;
    let recycled = Rc::default();
    let sink: IFileOperationProgressSink = RecycleOnly {
        recycled: Rc::clone(&recycled),
    }
    .into();
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(original.as_path()), None)?;
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NO_UI | FOFX_EARLYFAILURE | FOFX_RECYCLEONDELETE,
        )?;
        operation.DeleteItem(&item, &sink)?;
        operation.PerformOperations()?;
    }
    let recycled = recycled.take();
    match recycled {
        Some(recycled) if !original.exists() => Ok(Trashed { original, recycled }),
        _ => Err(io::Error::other(
            "Windows did not move it to the Recycle Bin",
        )),
    }
}

impl Trashed {
    pub fn original(&self) -> &Path {
        &self.original
    }

    /// Puts the file back under its old name. Never replaces a file that took its place.
    pub fn restore(&self) -> io::Result<()> {
        if let Some(folder) = self.original.parent() {
            fs::create_dir_all(folder)?;
        }
        unsafe {
            MoveFileExW(
                &HSTRING::from(self.recycled.as_path()),
                &HSTRING::from(self.original.as_path()),
                MOVE_FILE_FLAGS::default(),
            )
        }?;
        if let Some(record) = record_of(&self.recycled)
            && let Err(error) = fs::remove_file(&record)
        {
            tracing::debug!("cannot clear the Recycle Bin record: {error}");
        }
        Ok(())
    }
}

/// The Recycle Bin keeps where `$Rxyz.mp4` came from next to it, in `$Ixyz.mp4`.
fn record_of(recycled: &Path) -> Option<PathBuf> {
    let name = recycled.file_name()?.to_str()?;
    let rest = name.strip_prefix(CONTENT_PREFIX)?;
    Some(recycled.with_file_name(format!("{RECORD_PREFIX}{rest}")))
}

#[implement(IFileOperationProgressSink)]
struct RecycleOnly {
    recycled: Rc<RefCell<Option<PathBuf>>>,
}

impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(E_ABORT.into());
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> Result<()> {
        if let Some(item) = recycled.as_ref() {
            let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }?;
            let path = OsString::from_wide(unsafe { name.as_wide() });
            unsafe { CoTaskMemFree(Some(name.as_ptr().cast())) };
            self.recycled.replace(Some(path.into()));
        }
        Ok(())
    }

    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }

    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }

    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }

    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trashed_file_comes_back_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("Game").join("clip é.mp4");
        fs::create_dir(clip.parent().unwrap()).unwrap();
        fs::write(&clip, b"video").unwrap();
        let before = fs::metadata(&clip).unwrap();

        let trashed = move_to_trash(&clip).unwrap();
        assert!(!clip.exists());
        assert!(trashed.recycled.exists());
        fs::remove_dir(clip.parent().unwrap()).unwrap();

        trashed.restore().unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"video");
        let after = fs::metadata(&clip).unwrap();
        assert_eq!(after.created().unwrap(), before.created().unwrap());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        assert!(!trashed.recycled.exists());
        assert!(!record_of(&trashed.recycled).unwrap().exists());
    }

    #[test]
    fn restoring_never_replaces_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        fs::write(&clip, b"old").unwrap();
        let trashed = move_to_trash(&clip).unwrap();
        fs::write(&clip, b"new").unwrap();
        assert!(trashed.restore().is_err());
        assert_eq!(fs::read(&clip).unwrap(), b"new");
        fs::remove_file(&clip).unwrap();
        trashed.restore().unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"old");
    }

    #[test]
    fn a_file_in_use_or_gone_stays_out_of_the_trash() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        assert!(move_to_trash(&clip).is_err());
        fs::write(&clip, b"video").unwrap();
        let open = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&clip)
            .unwrap();
        assert!(move_to_trash(&clip).is_err());
        drop(open);
        assert!(clip.exists());
    }
}
