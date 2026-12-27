use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_INSERT, VK_LWIN, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG,
    PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP,
    WM_KEYDOWN, WM_SYSKEYDOWN, WM_TIMER,
};

pub(super) const WM_LONE_KEY: u32 = WM_APP + 1;

const REINSTALL_EVERY: Duration = Duration::from_secs(60);
pub(super) const NAVIGATION: [u16; 6] = [
    VK_PRIOR.0,
    VK_NEXT.0,
    VK_HOME.0,
    VK_END.0,
    VK_INSERT.0,
    VK_DELETE.0,
];

struct Watch {
    vk: u32,
    id: i32,
    thread_id: u32,
}

static WATCHES: Mutex<Vec<Watch>> = Mutex::new(Vec::new());
static HOOK_THREAD: OnceLock<Result<(), String>> = OnceLock::new();

/// Posts `WM_LONE_KEY` with `id` to `thread_id` when `vk` goes down with no modifier held,
/// without taking the key from other apps.
pub(super) fn watch(vk: u32, id: i32, thread_id: u32) -> Result<(), String> {
    HOOK_THREAD.get_or_init(start_hook_thread).clone()?;
    lock().push(Watch { vk, id, thread_id });
    Ok(())
}

pub(super) fn unwatch(id: i32) {
    lock().retain(|w| w.id != id);
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    WATCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn start_hook_thread() -> Result<(), String> {
    let (ready, started) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("key-hook".to_owned())
        .spawn(move || {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
            let mut hook = match install() {
                Ok(hook) => hook,
                Err(error) => {
                    let _ = ready.send(Err(error.message()));
                    return;
                }
            };
            let _ = ready.send(Ok(()));
            let every = u32::try_from(REINSTALL_EVERY.as_millis()).unwrap_or(u32::MAX);
            unsafe { SetTimer(None, 0, every, None) };
            let mut message = MSG::default();
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                if message.message == WM_TIMER
                    && let Ok(fresh) = install()
                {
                    let _ = unsafe { UnhookWindowsHookEx(hook) };
                    hook = fresh;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    started
        .recv()
        .unwrap_or_else(|_| Err("the key hook thread stopped".to_owned()))
}

fn install() -> windows::core::Result<HHOOK> {
    let module = unsafe { GetModuleHandleW(None) }?;
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0) }
}

fn is_down(vk: u16) -> bool {
    let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
    state < 0
}

fn on_key_down(info: &KBDLLHOOKSTRUCT) {
    let Ok(vk) = u16::try_from(info.vkCode) else {
        return;
    };
    if NAVIGATION.contains(&vk) && (info.flags & LLKHF_EXTENDED).0 == 0 {
        return;
    }
    if is_down(vk)
        || [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter()
            .any(|m| is_down(m.0))
    {
        return;
    }
    let Ok(watches) = WATCHES.try_lock() else {
        return;
    };
    for watch in watches.iter().filter(|w| w.vk == info.vkCode) {
        let id = usize::try_from(watch.id).unwrap_or_default();
        let _ = unsafe { PostThreadMessageW(watch.thread_id, WM_LONE_KEY, WPARAM(id), LPARAM(0)) };
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pressed = matches!(u32::try_from(wparam.0), Ok(WM_KEYDOWN | WM_SYSKEYDOWN));
    if code == HC_ACTION as i32 && pressed {
        on_key_down(unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) });
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
