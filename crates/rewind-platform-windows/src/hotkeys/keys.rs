use rewind_core::hotkey::{Hotkey, Key};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub(super) fn modifiers(hotkey: Hotkey) -> HOT_KEY_MODIFIERS {
    let m = hotkey.modifiers();
    let mut flags = MOD_NOREPEAT;
    for (on, flag) in [
        (m.ctrl, MOD_CONTROL),
        (m.alt, MOD_ALT),
        (m.shift, MOD_SHIFT),
        (m.win, MOD_WIN),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

pub(super) fn virtual_key(key: Key) -> u32 {
    let vk = match key {
        Key::Letter(c) => VIRTUAL_KEY(c as u16),
        Key::Digit(d) => VIRTUAL_KEY(u16::from(b'0' + d)),
        Key::Numpad(d) => VIRTUAL_KEY(VK_NUMPAD0.0 + u16::from(d)),
        Key::Function(n) => VIRTUAL_KEY(VK_F1.0 + u16::from(n) - 1),
        Key::Symbol(c) => symbol(c),
        Key::Space => VK_SPACE,
        Key::Tab => VK_TAB,
        Key::Up => VK_UP,
        Key::Down => VK_DOWN,
        Key::Left => VK_LEFT,
        Key::Right => VK_RIGHT,
        Key::Insert => VK_INSERT,
        Key::Delete => VK_DELETE,
        Key::Home => VK_HOME,
        Key::End => VK_END,
        Key::PageUp => VK_PRIOR,
        Key::PageDown => VK_NEXT,
        Key::PrintScreen => VK_SNAPSHOT,
        Key::Pause => VK_PAUSE,
    };
    u32::from(vk.0)
}

pub(super) fn key(vk: VIRTUAL_KEY) -> Option<Key> {
    Key::all().find(|key| virtual_key(*key) == u32::from(vk.0))
}

fn symbol(c: char) -> VIRTUAL_KEY {
    match c {
        '`' => VK_OEM_3,
        '-' => VK_OEM_MINUS,
        '=' => VK_OEM_PLUS,
        '[' => VK_OEM_4,
        ']' => VK_OEM_6,
        '\\' => VK_OEM_5,
        ';' => VK_OEM_1,
        '\'' => VK_OEM_7,
        ',' => VK_OEM_COMMA,
        '.' => VK_OEM_PERIOD,
        _ => VK_OEM_2,
    }
}
