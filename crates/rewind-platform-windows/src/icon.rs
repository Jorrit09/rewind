use std::path::Path;

use windows::Win32::Foundation::S_OK;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, ReleaseDC,
};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::HSTRING;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    /// Rows from the top, four bytes per pixel, not premultiplied.
    pub rgba: Vec<u8>,
}

/// The program's own icon at `size` pixels, or `None` when it has none.
pub fn exe_icon(exe: &Path, size: u16) -> Option<IconImage> {
    let mut icon = HICON::default();
    let found = unsafe {
        SHDefExtractIconW(
            &HSTRING::from(exe),
            0,
            0,
            Some(&raw mut icon),
            None,
            u32::from(size),
        )
    };
    if found != S_OK || icon.is_invalid() {
        return None;
    }
    let icon = Icon(icon);
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon.0, &raw mut info) }.ok()?;
    let mask = Bitmap(info.hbmMask);
    let color = Bitmap(info.hbmColor);
    if color.0.is_invalid() {
        return None;
    }
    let screen = Screen::get()?;
    let (width, height) = color.size()?;
    let mut bgra = color.pixels(&screen, width, height)?;
    if bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        let mask = mask.pixels(&screen, width, height)?;
        for (pixel, masked) in bgra
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.as_chunks::<4>().0)
        {
            pixel[3] = if masked[..3] == [0, 0, 0] { u8::MAX } else { 0 };
        }
    }
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(IconImage {
        width,
        height,
        rgba: bgra,
    })
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

impl Bitmap {
    fn size(&self) -> Option<(u32, u32)> {
        let mut bitmap = BITMAP::default();
        let written = unsafe {
            GetObjectW(
                self.0.into(),
                i32::try_from(size_of::<BITMAP>()).ok()?,
                Some((&raw mut bitmap).cast()),
            )
        };
        if written == 0 {
            return None;
        }
        Some((
            u32::try_from(bitmap.bmWidth).ok()?,
            u32::try_from(bitmap.bmHeight).ok()?,
        ))
    }

    fn pixels(&self, screen: &Screen, width: u32, height: u32) -> Option<Vec<u8>> {
        if self.0.is_invalid() || width == 0 || height == 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
                biWidth: i32::try_from(width).ok()?,
                biHeight: -i32::try_from(height).ok()?,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; usize::try_from(width * height * 4).ok()?];
        let lines = unsafe {
            GetDIBits(
                screen.0,
                self.0,
                0,
                height,
                Some(pixels.as_mut_ptr().cast()),
                &raw mut info,
                DIB_RGB_COLORS,
            )
        };
        (u32::try_from(lines).ok()? == height).then_some(pixels)
    }
}

struct Screen(HDC);

impl Screen {
    fn get() -> Option<Self> {
        let dc = unsafe { GetDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gives_its_icon() {
        let explorer = Path::new(r"C:\Windows\explorer.exe");
        let icon = exe_icon(explorer, 32).unwrap();
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == u8::MAX)
        );
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 0)
        );
    }

    #[test]
    fn a_missing_program_gives_none() {
        assert_eq!(exe_icon(Path::new(r"C:\Missing\Nothing.exe"), 32), None);
    }
}
