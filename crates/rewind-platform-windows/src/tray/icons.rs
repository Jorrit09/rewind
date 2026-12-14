use rewind_core::status::RecorderStatus;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR, SM_CXSMICON,
};
use windows::core::{Error, w};

use crate::registry::read_dword;

const ICON_FORMAT: u32 = 0x0003_0000;

const RECORDING_DARK: &[u8] =
    include_bytes!("../../../../assets/brand/tray/tray-recording-dark.ico");
const RECORDING_LIGHT: &[u8] =
    include_bytes!("../../../../assets/brand/tray/tray-recording-light.ico");
const PAUSED_DARK: &[u8] = include_bytes!("../../../../assets/brand/tray/tray-paused-dark.ico");
const PAUSED_LIGHT: &[u8] = include_bytes!("../../../../assets/brand/tray/tray-paused-light.ico");
const ERROR_DARK: &[u8] = include_bytes!("../../../../assets/brand/tray/tray-error-dark.ico");
const ERROR_LIGHT: &[u8] = include_bytes!("../../../../assets/brand/tray/tray-error-light.ico");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Taskbar {
    Dark,
    Light,
}

pub(super) struct Icon(pub HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

pub(super) fn taskbar() -> Taskbar {
    let light = read_dword(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("SystemUsesLightTheme"),
    );
    match light {
        Some(1) => Taskbar::Light,
        _ => Taskbar::Dark,
    }
}

pub(super) fn load(status: RecorderStatus, taskbar: Taskbar) -> windows::core::Result<Icon> {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.max(16);
    let image =
        pick(file(status, taskbar), size.unsigned_abs()).ok_or(Error::from(E_INVALIDARG))?;
    let icon =
        unsafe { CreateIconFromResourceEx(image, true, ICON_FORMAT, size, size, LR_DEFAULTCOLOR) }?;
    Ok(Icon(icon))
}

fn file(status: RecorderStatus, taskbar: Taskbar) -> &'static [u8] {
    match (status, taskbar) {
        (RecorderStatus::Recording, Taskbar::Dark) => RECORDING_DARK,
        (RecorderStatus::Recording, Taskbar::Light) => RECORDING_LIGHT,
        (RecorderStatus::Paused, Taskbar::Dark) => PAUSED_DARK,
        (RecorderStatus::Paused, Taskbar::Light) => PAUSED_LIGHT,
        (RecorderStatus::Error, Taskbar::Dark) => ERROR_DARK,
        (RecorderStatus::Error, Taskbar::Light) => ERROR_LIGHT,
    }
}

/// The image in an .ico file that fits `size` best: the smallest one at least that big, else the biggest.
fn pick(ico: &[u8], size: u32) -> Option<&[u8]> {
    let count = usize::from(u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?));
    let mut best: Option<(u32, &[u8])> = None;
    for index in 0..count {
        let entry = ico.get(6 + 16 * index..6 + 16 * (index + 1))?;
        let width = match entry[0] {
            0 => 256,
            width => u32::from(width),
        };
        let len = usize::try_from(u32::from_le_bytes(entry[8..12].try_into().ok()?)).ok()?;
        let offset = usize::try_from(u32::from_le_bytes(entry[12..16].try_into().ok()?)).ok()?;
        let image = ico.get(offset..offset.checked_add(len)?)?;
        let better = match best {
            None => true,
            Some((current, _)) if current >= size => width >= size && width < current,
            Some((current, _)) => width > current,
        };
        if better {
            best = Some((width, image));
        }
    }
    best.map(|(_, image)| image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ico(widths: &[u8]) -> Vec<u8> {
        let mut file = vec![0, 0, 1, 0];
        file.extend(u16::try_from(widths.len()).unwrap().to_le_bytes());
        let first = 6 + 16 * widths.len();
        for (index, &width) in widths.iter().enumerate() {
            file.extend([width, width, 0, 0, 1, 0, 32, 0]);
            file.extend(1u32.to_le_bytes());
            file.extend(u32::try_from(first + index).unwrap().to_le_bytes());
        }
        file.extend(widths);
        file
    }

    #[test]
    fn picks_the_closest_image_that_is_big_enough() {
        let file = ico(&[16, 32, 24, 64]);
        assert_eq!(pick(&file, 16), Some(&[16][..]));
        assert_eq!(pick(&file, 20), Some(&[24][..]));
        assert_eq!(pick(&file, 32), Some(&[32][..]));
        assert_eq!(pick(&file, 40), Some(&[64][..]));
        assert_eq!(pick(&file, 128), Some(&[64][..]));
        assert_eq!(pick(&ico(&[0]), 64), Some(&[0][..]));
    }

    #[test]
    fn broken_files_give_nothing() {
        assert_eq!(pick(&[], 16), None);
        assert_eq!(pick(&ico(&[]), 16), None);
        let mut cut = ico(&[16, 32]);
        cut.truncate(30);
        assert_eq!(pick(&cut, 16), None);
    }

    #[test]
    fn every_state_has_an_icon_for_both_taskbars() {
        for status in [
            RecorderStatus::Recording,
            RecorderStatus::Paused,
            RecorderStatus::Error,
        ] {
            for taskbar in [Taskbar::Dark, Taskbar::Light] {
                assert!(!load(status, taskbar).unwrap().0.is_invalid());
            }
        }
        let _ = taskbar();
    }
}
