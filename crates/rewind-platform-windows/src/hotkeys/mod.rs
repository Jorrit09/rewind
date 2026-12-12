mod hook;
mod keys;

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;

use rewind_core::hotkey::Hotkey;
use rewind_core::platform::{HotkeyRegisterError, Hotkeys};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_QUIT,
};

type Callback = Box<dyn FnMut() + Send>;

enum Command {
    Register(
        Hotkey,
        Callback,
        SyncSender<Result<(), HotkeyRegisterError>>,
    ),
    Unregister(Hotkey, SyncSender<()>),
}

/// Global hotkeys, handled on a thread of their own; callbacks run on that thread. Hotkeys with a
/// modifier use `RegisterHotKey` and take the key; a key alone is watched with a keyboard hook and
/// keeps working in other apps.
pub struct WinHotkeys {
    thread_id: u32,
    commands: Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

impl WinHotkeys {
    pub fn start() -> io::Result<Self> {
        let (commands, queue) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("hotkeys".to_owned())
            .spawn(move || run(&queue, &ready))?;
        let thread_id = started
            .recv()
            .map_err(|_| io::Error::other("the hotkey thread did not start"))?;
        Ok(Self {
            thread_id,
            commands,
            worker: Some(worker),
        })
    }

    fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
            && unsafe { PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

impl Hotkeys for WinHotkeys {
    fn register(&mut self, hotkey: Hotkey, on_press: Callback) -> Result<(), HotkeyRegisterError> {
        let (reply, result) = mpsc::sync_channel(1);
        let stopped = || HotkeyRegisterError::Platform {
            hotkey,
            message: "the hotkey thread has stopped".to_owned(),
        };
        if !self.send(Command::Register(hotkey, on_press, reply)) {
            return Err(stopped());
        }
        result.recv().unwrap_or_else(|_| Err(stopped()))
    }

    fn unregister(&mut self, hotkey: Hotkey) {
        let (reply, done) = mpsc::sync_channel(1);
        if self.send(Command::Unregister(hotkey, reply)) {
            let _ = done.recv();
        }
    }
}

impl Drop for WinHotkeys {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Registry {
    ids: HashMap<Hotkey, i32>,
    callbacks: HashMap<i32, Callback>,
    next_id: i32,
}

impl Registry {
    fn new() -> Self {
        Self {
            ids: HashMap::new(),
            callbacks: HashMap::new(),
            next_id: 1,
        }
    }

    fn register(&mut self, hotkey: Hotkey, callback: Callback) -> Result<(), HotkeyRegisterError> {
        if let Some(id) = self.ids.get(&hotkey) {
            self.callbacks.insert(*id, callback);
            return Ok(());
        }
        let id = self.next_id;
        let vk = keys::virtual_key(hotkey.key());
        let registered = if hotkey.modifiers().is_empty() {
            hook::watch(vk, id, unsafe { GetCurrentThreadId() })
                .map_err(|message| HotkeyRegisterError::Platform { hotkey, message })
        } else {
            unsafe { RegisterHotKey(None, id, keys::modifiers(hotkey), vk) }
                .map_err(|error| registration_error(hotkey, &error))
        };
        registered?;
        self.next_id += 1;
        self.ids.insert(hotkey, id);
        self.callbacks.insert(id, callback);
        Ok(())
    }

    fn unregister(&mut self, hotkey: Hotkey) {
        if let Some(id) = self.ids.remove(&hotkey) {
            self.callbacks.remove(&id);
            if hotkey.modifiers().is_empty() {
                hook::unwatch(id);
            } else {
                let _ = unsafe { UnregisterHotKey(None, id) };
            }
        }
    }

    fn press(&mut self, id: i32) {
        if let Some(callback) = self.callbacks.get_mut(&id) {
            callback();
        }
    }
}

fn registration_error(hotkey: Hotkey, error: &windows::core::Error) -> HotkeyRegisterError {
    if error.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
        HotkeyRegisterError::InUse(hotkey)
    } else {
        HotkeyRegisterError::Platform {
            hotkey,
            message: error.message(),
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        for (hotkey, id) in &self.ids {
            if hotkey.modifiers().is_empty() {
                hook::unwatch(*id);
            } else {
                let _ = unsafe { UnregisterHotKey(None, *id) };
            }
        }
    }
}

fn run(commands: &Receiver<Command>, ready: &SyncSender<u32>) {
    let mut message = MSG::default();
    let _ = unsafe { PeekMessageW(&mut message, None, WM_APP, WM_APP, PM_NOREMOVE) };
    if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    let mut registry = Registry::new();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        match message.message {
            WM_HOTKEY | hook::WM_LONE_KEY => {
                registry.press(i32::try_from(message.wParam.0).unwrap_or(-1));
            }
            WM_APP => {
                for command in commands.try_iter() {
                    match command {
                        Command::Register(hotkey, callback, reply) => {
                            let _ = reply.send(registry.register(hotkey, callback));
                        }
                        Command::Unregister(hotkey, reply) => {
                            registry.unregister(hotkey);
                            let _ = reply.send(());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_F24,
        VK_PRIOR, keybd_event,
    };

    use super::*;

    fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) {
        unsafe { keybd_event(u8::try_from(vk.0).unwrap(), 0, flags, 0) };
    }

    fn hotkey(text: &str) -> Hotkey {
        text.parse().unwrap()
    }

    #[test]
    fn register_unregister_and_reregister() {
        let mut hotkeys = WinHotkeys::start().unwrap();
        let key = hotkey("Ctrl+Alt+Shift+F23");
        hotkeys.register(key, Box::new(|| {})).unwrap();
        hotkeys.register(key, Box::new(|| {})).unwrap();
        hotkeys.unregister(key);
        hotkeys.unregister(key);
        hotkeys.register(key, Box::new(|| {})).unwrap();
    }

    #[test]
    fn a_hotkey_taken_by_another_owner_is_in_use() {
        let mut first = WinHotkeys::start().unwrap();
        let mut second = WinHotkeys::start().unwrap();
        let key = hotkey("Ctrl+Alt+Shift+F22");
        first.register(key, Box::new(|| {})).unwrap();
        let taken = second.register(key, Box::new(|| {}));
        assert!(
            matches!(taken, Err(HotkeyRegisterError::InUse(k)) if k == key),
            "{taken:?}"
        );
        drop(first);
        second.register(key, Box::new(|| {})).unwrap();
    }

    #[test]
    #[ignore = "sends real key presses"]
    fn a_key_alone_fires_once_per_press_and_not_with_modifiers() {
        let mut hotkeys = WinHotkeys::start().unwrap();
        let (sender, presses) = mpsc::channel();
        let sender_for_pgup = sender.clone();
        hotkeys
            .register(hotkey("F24"), Box::new(move || sender.send(()).unwrap()))
            .unwrap();
        let count = || {
            std::thread::sleep(Duration::from_millis(300));
            presses.try_iter().count()
        };

        key(VK_F24, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYEVENTF_KEYUP);
        assert_eq!(count(), 1, "held key repeats");

        key(VK_CONTROL, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYEVENTF_KEYUP);
        key(VK_CONTROL, KEYEVENTF_KEYUP);
        assert_eq!(count(), 0, "fired with Ctrl held");

        key(VK_F24, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYEVENTF_KEYUP);
        assert_eq!(count(), 1);

        hotkeys
            .register(
                hotkey("PgUp"),
                Box::new({
                    let sender = sender_for_pgup.clone();
                    move || sender.send(()).unwrap()
                }),
            )
            .unwrap();
        key(VK_PRIOR, KEYBD_EVENT_FLAGS(0));
        key(VK_PRIOR, KEYEVENTF_KEYUP);
        assert_eq!(count(), 0, "numpad 9 counted as PgUp");
        key(VK_PRIOR, KEYEVENTF_EXTENDEDKEY);
        key(VK_PRIOR, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        assert_eq!(count(), 1);

        hotkeys.unregister(hotkey("F24"));
        key(VK_F24, KEYBD_EVENT_FLAGS(0));
        key(VK_F24, KEYEVENTF_KEYUP);
        assert_eq!(count(), 0, "fired after unregister");
    }
}
