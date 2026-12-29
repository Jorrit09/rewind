use std::cell::RefCell;

use rewind_core::hotkey::{Hotkey, HotkeyError, Key, Modifiers};
use rewind_core::platform::KeyPress;
use rewind_core::status::HOTKEY_CHOICE;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_ESCAPE, VK_F4, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL,
    VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_TAB,
};
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use super::{hook, keys};
use crate::activity::own_window_in_front;
use crate::instance::Presence;
use crate::win::MessageThread;

const GENERIC_DESKTOP: u16 = 1;
const KEYBOARD: u16 = 6;

type Handler = Box<dyn FnMut(KeyPress) + Send>;

/// Hears which keys are pressed while a window of this program is in front, before any other
/// app. A press counts when the key is released, so holding it does not also use the hotkey it
/// became. The recorder may hear a key first, so it is told to ignore its hotkey meanwhile.
pub struct KeyListener {
    _thread: MessageThread,
    _presence: Presence,
}

struct Listening {
    on_press: Handler,
    held: Modifiers,
    pressed: Option<(VIRTUAL_KEY, KeyPress)>,
}

enum Action {
    Pass,
    Take,
    Report(KeyPress),
}

thread_local! {
    static LISTENING: RefCell<Option<Listening>> = const { RefCell::new(None) };
}

impl KeyListener {
    pub fn start(on_press: Handler) -> Result<Self, String> {
        let presence = Presence::announce(HOTKEY_CHOICE).map_err(|e| e.message())?;
        stop_raw_keyboard();
        MessageThread::start(
            "key-listener",
            move || {
                LISTENING.set(Some(Listening {
                    on_press,
                    held: Modifiers::default(),
                    pressed: None,
                }));
                let module = unsafe { GetModuleHandleW(None) }.map_err(|e| e.message())?;
                unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0) }
                    .map_err(|e| e.message())
            },
            |_| {},
            |hook| {
                let _ = unsafe { UnhookWindowsHookEx(hook) };
                LISTENING.set(None);
            },
        )
        .map(|thread| Self {
            _thread: thread,
            _presence: presence,
        })
    }
}

/// Windows skips the keyboard hook of a program that also asked for raw keyboard input, which
/// winit does for every program with a window.
fn stop_raw_keyboard() {
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: KEYBOARD,
        dwFlags: RIDEV_REMOVE,
        ..Default::default()
    };
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    if let Err(error) = unsafe { RegisterRawInputDevices(&[keyboard], size) } {
        tracing::debug!("raw keyboard input was not on: {error}");
    }
}

impl Listening {
    fn on_key(&mut self, vk: VIRTUAL_KEY, extended: bool, down: bool) -> Action {
        let held = match vk {
            VK_LCONTROL | VK_RCONTROL => &mut self.held.ctrl,
            VK_LMENU | VK_RMENU => &mut self.held.alt,
            VK_LSHIFT | VK_RSHIFT => &mut self.held.shift,
            VK_LWIN | VK_RWIN => {
                self.held.win = down;
                return Action::Take;
            }
            _ if !down => {
                return match self.pressed.take_if(|(key, _)| *key == vk) {
                    Some((_, press)) => Action::Report(press),
                    None => Action::Pass,
                };
            }
            VK_TAB | VK_F4 if self.held.alt => return Action::Pass,
            // To go to a button and press it, also while this waits for a key.
            VK_TAB | VK_RETURN if !self.held.ctrl && !self.held.alt && !self.held.win => {
                return Action::Pass;
            }
            _ if self.pressed.is_some_and(|(key, _)| key == vk) => return Action::Take,
            _ => {
                self.pressed = Some((vk, self.press(vk, extended)));
                return Action::Take;
            }
        };
        *held = down;
        Action::Pass
    }

    fn press(&self, vk: VIRTUAL_KEY, extended: bool) -> KeyPress {
        if vk == VK_ESCAPE {
            return KeyPress::Cancelled;
        }
        let Some(key) = keys::key(vk).filter(|_| extended || !hook::NAVIGATION.contains(&vk.0))
        else {
            return KeyPress::Unusable;
        };
        hotkey_or_reason(self.held, key)
    }
}

fn hotkey_or_reason(held: Modifiers, key: Key) -> KeyPress {
    match Hotkey::new(held, key) {
        Ok(hotkey) => KeyPress::Hotkey(hotkey),
        Err(HotkeyError::NeedsModifier(_)) => KeyPress::NeedsModifier(key),
        Err(_) => KeyPress::Unusable,
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && own_window_in_front() {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(u32::try_from(wparam.0), Ok(WM_KEYDOWN | WM_SYSKEYDOWN));
        let vk = VIRTUAL_KEY(u16::try_from(info.vkCode).unwrap_or_default());
        let extended = (info.flags & LLKHF_EXTENDED).0 != 0;
        let taken = LISTENING.with(|listening| {
            let Ok(mut listening) = listening.try_borrow_mut() else {
                return false;
            };
            let Some(listening) = listening.as_mut() else {
                return false;
            };
            match listening.on_key(vk, extended, down) {
                Action::Pass => false,
                Action::Take => true,
                Action::Report(press) => {
                    (listening.on_press)(press);
                    true
                }
            }
        });
        if taken {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F10, VK_PRIOR, VK_S};

    use super::*;

    fn listening() -> Listening {
        Listening {
            on_press: Box::new(|_| {}),
            held: Modifiers::default(),
            pressed: None,
        }
    }

    fn pressed(listening: &mut Listening, vk: VIRTUAL_KEY, extended: bool) -> Option<KeyPress> {
        listening.on_key(vk, extended, true);
        match listening.on_key(vk, extended, false) {
            Action::Report(press) => Some(press),
            Action::Pass | Action::Take => None,
        }
    }

    fn hotkey(text: &str) -> Option<KeyPress> {
        Some(KeyPress::Hotkey(text.parse().unwrap()))
    }

    #[test]
    fn a_key_alone_or_with_held_modifiers_is_a_hotkey() {
        let mut keys = listening();
        assert_eq!(pressed(&mut keys, VK_PRIOR, true), hotkey("PageUp"));
        keys.on_key(VK_LMENU, false, true);
        assert_eq!(pressed(&mut keys, VK_F10, false), hotkey("Alt+F10"));
        keys.on_key(VK_LMENU, false, false);
        assert_eq!(pressed(&mut keys, VK_F10, false), hotkey("F10"));
        keys.on_key(VK_RCONTROL, true, true);
        keys.on_key(VK_LWIN, true, true);
        assert_eq!(pressed(&mut keys, VK_S, false), hotkey("Ctrl+Win+S"));
    }

    #[test]
    fn a_held_key_counts_once_with_the_modifiers_it_started_with() {
        let mut keys = listening();
        keys.on_key(VK_LCONTROL, false, true);
        assert!(matches!(keys.on_key(VK_S, false, true), Action::Take));
        keys.on_key(VK_LCONTROL, false, false);
        assert!(matches!(keys.on_key(VK_S, false, true), Action::Take));
        let Action::Report(KeyPress::Hotkey(chosen)) = keys.on_key(VK_S, false, false) else {
            panic!("the release did not count");
        };
        assert_eq!(chosen, "Ctrl+S".parse().unwrap());
        assert!(matches!(keys.on_key(VK_S, false, false), Action::Pass));
    }

    #[test]
    fn keys_that_cannot_be_a_hotkey_say_why() {
        let mut keys = listening();
        assert_eq!(
            pressed(&mut keys, VK_S, false),
            Some(KeyPress::NeedsModifier(Key::Letter('S')))
        );
        assert_eq!(
            pressed(&mut keys, VK_PRIOR, false),
            Some(KeyPress::Unusable)
        );
        assert_eq!(
            pressed(&mut keys, VK_ESCAPE, false),
            Some(KeyPress::Cancelled)
        );
    }

    #[test]
    fn leaving_the_window_with_the_keyboard_still_works() {
        let mut keys = listening();
        keys.on_key(VK_LMENU, false, true);
        assert_eq!(pressed(&mut keys, VK_TAB, false), None);
        assert_eq!(pressed(&mut keys, VK_F4, false), None);
    }

    #[test]
    fn the_buttons_still_work_with_the_keyboard() {
        let mut keys = listening();
        assert_eq!(pressed(&mut keys, VK_TAB, false), None);
        assert_eq!(pressed(&mut keys, VK_RETURN, false), None);
        keys.on_key(VK_LSHIFT, false, true);
        assert_eq!(pressed(&mut keys, VK_TAB, false), None);
        keys.on_key(VK_LSHIFT, false, false);
        keys.on_key(VK_LCONTROL, false, true);
        assert!(pressed(&mut keys, VK_RETURN, false).is_some());
    }

    #[test]
    fn starts_and_stops() {
        drop(KeyListener::start(Box::new(|_| {})).unwrap());
        drop(KeyListener::start(Box::new(|_| {})).unwrap());
    }
}
