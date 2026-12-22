use rewind_core::status::RecorderStatus;
use rewind_core::tray::{OPEN_APP, OPEN_FOLDER, OPEN_SETTINGS, QUIT, TrayCommand, pause_label};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetSystemMetrics, HMENU, MENU_ITEM_FLAGS, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, SM_MENUDROPALIGNMENT, SetForegroundWindow,
    SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::{HSTRING, PCSTR, w};

const STATUS: usize = 1;
const PAUSE: usize = 2;
const OPEN: usize = 3;
const EXIT: usize = 4;
const SETTINGS: usize = 5;
const INFO: usize = 6;
const APP: usize = 7;
const FORCE_DARK: i32 = 2;

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

pub(super) fn show(
    window: HWND,
    at: POINT,
    status: RecorderStatus,
    info: &[String],
) -> Option<TrayCommand> {
    let menu = Menu(unsafe { CreatePopupMenu() }.ok()?);
    let top = [
        (MF_STRING | MF_GRAYED, STATUS, status.summary()),
        (MF_SEPARATOR, 0, ""),
        (MF_STRING, APP, OPEN_APP),
        (MF_STRING, PAUSE, pause_label(status)),
        (MF_STRING, OPEN, OPEN_FOLDER),
        (MF_STRING, SETTINGS, OPEN_SETTINGS),
        (MF_SEPARATOR, 0, ""),
    ];
    let lines = info
        .iter()
        .map(|line| (MF_STRING | MF_GRAYED, INFO, line.as_str()));
    let items = top
        .into_iter()
        .chain(lines)
        .chain([(MF_STRING, EXIT, QUIT)]);
    for (flags, id, text) in items {
        append(&menu, flags, id, text).ok()?;
    }
    let _ = unsafe { SetMenuDefaultItem(menu.0, APP as u32, 0) };
    let horizontal = if unsafe { GetSystemMetrics(SM_MENUDROPALIGNMENT) } != 0 {
        TPM_RIGHTALIGN
    } else {
        TPM_LEFTALIGN
    };
    let _ = unsafe { SetForegroundWindow(window) };
    let chosen = unsafe {
        TrackPopupMenuEx(
            menu.0,
            (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | horizontal).0,
            at.x,
            at.y,
            window,
            None,
        )
    };
    let _ = unsafe { PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)) };
    match usize::try_from(chosen.0).ok()? {
        APP => Some(TrayCommand::OpenApp),
        PAUSE => Some(TrayCommand::SetPaused(status != RecorderStatus::Paused)),
        OPEN => Some(TrayCommand::OpenFolder),
        SETTINGS => Some(TrayCommand::OpenSettings),
        EXIT => Some(TrayCommand::Quit),
        _ => None,
    }
}

fn append(menu: &Menu, flags: MENU_ITEM_FLAGS, id: usize, text: &str) -> windows::core::Result<()> {
    unsafe { AppendMenuW(menu.0, flags, id, &HSTRING::from(text)) }
}

/// Windows only draws dark menus for apps that opt in through two unnamed uxtheme exports
/// (ordinal 135 sets the app mode, 136 reloads the menu theme). Older builds lack them.
pub(super) fn prefer_dark() {
    let Ok(uxtheme) = (unsafe { LoadLibraryW(w!("uxtheme.dll")) }) else {
        return;
    };
    let ordinal = |number: usize| unsafe { GetProcAddress(uxtheme, PCSTR(number as *const u8)) };
    if let Some(set_mode) = ordinal(135) {
        let set_mode: unsafe extern "system" fn(i32) -> i32 =
            unsafe { std::mem::transmute(set_mode) };
        unsafe { set_mode(FORCE_DARK) };
        if let Some(flush) = ordinal(136) {
            let flush: unsafe extern "system" fn() = unsafe { std::mem::transmute(flush) };
            unsafe { flush() };
        }
    }
}
