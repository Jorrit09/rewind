use crate::hotkey::{Hotkey, Key};

#[derive(Debug, thiserror::Error)]
pub enum HotkeyRegisterError {
    #[error("{0} is already used by another app")]
    InUse(Hotkey),
    #[error("cannot register {hotkey}: {message}")]
    Platform { hotkey: Hotkey, message: String },
}

/// What was pressed while the user chooses a hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPress {
    Hotkey(Hotkey),
    NeedsModifier(Key),
    Unusable,
    Cancelled,
}

pub trait Hotkeys {
    fn register(
        &mut self,
        hotkey: Hotkey,
        on_press: Box<dyn FnMut() + Send>,
    ) -> Result<(), HotkeyRegisterError>;

    fn unregister(&mut self, hotkey: Hotkey);
}
