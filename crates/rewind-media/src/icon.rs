use std::fs;
use std::io;
use std::path::Path;

use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;

use crate::thumbnail::{PictureError, encode, write};

/// Saves an icon as PNG, replacing the file in one step so a reader never sees half of it.
pub fn save_icon(file: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), PictureError> {
    let row = usize::try_from(width).map_err(|_| invalid())? * 4;
    let rows = usize::try_from(height).map_err(|_| invalid())?;
    if row == 0 || rows == 0 || row.checked_mul(rows) != Some(rgba.len()) {
        return Err(invalid().into());
    }
    let mut frame = AVFrame::new();
    frame.set_width(i32::try_from(width).map_err(|_| invalid())?);
    frame.set_height(i32::try_from(height).map_err(|_| invalid())?);
    frame.set_format(ffi::AV_PIX_FMT_RGBA);
    frame.alloc_buffer()?;
    let stride = usize::try_from(frame.linesize[0]).map_err(|_| invalid())?;
    for (y, source) in rgba.chunks_exact(row).enumerate() {
        unsafe {
            std::ptr::copy_nonoverlapping(source.as_ptr(), frame.data[0].add(y * stride), row);
        }
    }
    let data = encode::png(&frame)?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    write(file, &data)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "the icon size does not match its pixels",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_saved_as_png() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("icons").join("Game.png");
        let rgba: Vec<u8> = (0..3 * 2).flat_map(|i| [i * 40, 0, 255, 128]).collect();
        save_icon(&file, 3, 2, &rgba).unwrap();
        let png = fs::read(&file).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[16..24], &[0, 0, 0, 3, 0, 0, 0, 2]);
        assert_eq!(png[25], 6, "color type RGBA");
        assert_eq!(fs::read_dir(dir.path().join("icons")).unwrap().count(), 1);
        save_icon(&file, 3, 2, &rgba).unwrap();
    }

    #[test]
    fn pixels_that_do_not_fit_the_size_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Game.png");
        for (width, height, len) in [(3, 2, 23), (0, 2, 0), (2, 0, 0), (u32::MAX, 2, 8)] {
            assert!(save_icon(&file, width, height, &vec![0; len]).is_err());
        }
        assert!(!file.exists());
    }
}
