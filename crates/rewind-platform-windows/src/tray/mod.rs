mod icons;
mod menu;

use std::cell::RefCell;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use rewind_core::platform::MonitorId;
use rewind_core::status::RecorderStatus;
use rewind_core::tray::{TrayCommand, tooltip};
use rewind_core::update::version_code;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, DefWindowProcW, DestroyWindow, MSGFLT_ALLOW, PostMessageW,
    RegisterWindowMessageW, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_SETTINGCHANGE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::w;

use crate::remote::{
    RECORDER_CLASS, WM_ASK_MONITOR, WM_ASK_STATUS, WM_ASK_UPDATE, WM_INSTALL_UPDATE, WM_SET_PAUSED,
    announce_status,
};
use crate::win::{MessageThread, hidden_window};
use icons::{Icon, Taskbar};

const WM_TRAY: u32 = WM_APP + 1;
const WM_STATUS: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub type TrayHandler = Box<dyn FnMut(TrayCommand) + Send>;
/// Grayed lines near the bottom of the menu, such as the version, read each time it opens.
pub type InfoLines = Box<dyn Fn() -> Vec<String> + Send>;

/// What the app can ask about updates: the version that is ready, and to install it.
/// `install` returns whether the installer started.
pub struct TrayUpdates {
    pub ready: Box<dyn Fn() -> Option<String> + Send>,
    pub install: Box<dyn Fn() -> bool + Send>,
}

/// The notification area icon: shows whether Rewind records. A click opens the app, a right
/// click offers pause, the clips folder, the settings and quit.
pub struct Tray {
    thread: MessageThread,
    poster: TrayPoster,
}

#[derive(Clone)]
pub struct TrayPoster {
    statuses: Sender<RecorderStatus>,
    monitor: Arc<AtomicU32>,
    window: isize,
}

struct State {
    window: HWND,
    status: RecorderStatus,
    monitor: Arc<AtomicU32>,
    taskbar: Taskbar,
    icon: Option<Icon>,
    statuses: Receiver<RecorderStatus>,
    handler: TrayHandler,
    info: InfoLines,
    updates: TrayUpdates,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl Tray {
    pub fn start(handler: TrayHandler, info: InfoLines, updates: TrayUpdates) -> io::Result<Self> {
        let (statuses, queue) = channel();
        let (created, window) = channel();
        let monitor = Arc::<AtomicU32>::default();
        let shown_monitor = monitor.clone();
        let thread = MessageThread::start(
            "tray",
            move || {
                unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                menu::prefer_dark();
                let window = match create_window() {
                    Ok(window) => window,
                    Err(error) => {
                        if com {
                            unsafe { CoUninitialize() };
                        }
                        return Err(error.message());
                    }
                };
                let _ = created.send(window.0 as isize);
                let mut state = State {
                    window,
                    status: RecorderStatus::Recording,
                    monitor: shown_monitor,
                    taskbar: icons::taskbar(),
                    icon: None,
                    statuses: queue,
                    handler,
                    info,
                    updates,
                };
                state.add();
                STATE.set(Some(state));
                announce_status();
                Ok((window, com))
            },
            |_| {},
            |(window, com)| {
                if let Some(state) = STATE.take() {
                    state.remove();
                }
                let _ = unsafe { DestroyWindow(window) };
                announce_status();
                if com {
                    unsafe { CoUninitialize() };
                }
            },
        )
        .map_err(io::Error::other)?;
        let window = window.recv().map_err(io::Error::other)?;
        Ok(Self {
            thread,
            poster: TrayPoster {
                statuses,
                monitor,
                window,
            },
        })
    }

    pub fn poster(&self) -> TrayPoster {
        self.poster.clone()
    }

    pub fn stop(&mut self) {
        self.thread.stop();
    }
}

impl TrayPoster {
    /// Keeps which monitor is being recorded, for the app to ask.
    pub fn set_monitor(&self, monitor: Option<&MonitorId>) {
        let code = monitor.map_or(0, MonitorId::code);
        if self.monitor.swap(code, Ordering::Relaxed) != code {
            announce_status();
        }
    }

    pub fn set_status(&self, status: RecorderStatus) {
        if self.statuses.send(status).is_err() {
            return;
        }
        let window = HWND(self.window as *mut _);
        if let Err(error) = unsafe { PostMessageW(Some(window), WM_STATUS, WPARAM(0), LPARAM(0)) } {
            tracing::debug!("the tray icon is gone: {error}");
        }
    }
}

fn create_window() -> windows::core::Result<HWND> {
    TASKBAR_CREATED.store(
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        Ordering::Relaxed,
    );
    let window = hidden_window(RECORDER_CLASS, window_proc, WS_EX_TOOLWINDOW, WS_POPUP)?;
    for message in [
        WM_TRAY,
        WM_CLOSE,
        WM_ASK_STATUS,
        WM_ASK_MONITOR,
        WM_SET_PAUSED,
        WM_ASK_UPDATE,
        WM_INSTALL_UPDATE,
        WM_SETTINGCHANGE,
        TASKBAR_CREATED.load(Ordering::Relaxed),
    ] {
        if message != 0 {
            let _ = unsafe { ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None) };
        }
    }
    Ok(window)
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_CONTEXTMENU => open_menu(window, anchor(wparam)),
                NIN_SELECT | NIN_KEYSELECT => {
                    with_state(|state| (state.handler)(TrayCommand::OpenApp));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_STATUS => {
            with_state(State::take_status);
            LRESULT(0)
        }
        WM_ASK_STATUS => {
            let status = with_state(|state| state.status.code()).unwrap_or_default();
            LRESULT(status as isize)
        }
        WM_ASK_MONITOR => {
            let monitor = with_state(|state| state.monitor.load(Ordering::Relaxed));
            LRESULT(monitor.unwrap_or_default() as isize)
        }
        WM_SET_PAUSED => {
            with_state(|state| (state.handler)(TrayCommand::SetPaused(wparam.0 != 0)));
            LRESULT(0)
        }
        WM_ASK_UPDATE => {
            let ready = with_state(|state| (state.updates.ready)()).flatten();
            let code = ready.and_then(|version| version_code(&version));
            LRESULT(code.unwrap_or_default() as isize)
        }
        WM_INSTALL_UPDATE => {
            let started = with_state(|state| (state.updates.install)()).unwrap_or_default();
            LRESULT(isize::from(started))
        }
        WM_CLOSE => {
            with_state(|state| (state.handler)(TrayCommand::Quit));
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            with_state(State::follow_taskbar);
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        _ if message != 0 && message == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_state(State::add);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn anchor(wparam: WPARAM) -> POINT {
    POINT {
        x: i32::from((wparam.0 & 0xFFFF) as u16 as i16),
        y: i32::from(((wparam.0 >> 16) & 0xFFFF) as u16 as i16),
    }
}

fn open_menu(window: HWND, at: POINT) {
    let Some((status, info)) = with_state(|state| (state.status, (state.info)())) else {
        return;
    };
    if let Some(command) = menu::show(window, at, status, &info) {
        with_state(|state| (state.handler)(command));
    }
}

fn with_state<T>(action: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|state| {
        let mut state = state.try_borrow_mut().ok()?;
        state.as_mut().map(action)
    })
}

impl State {
    fn take_status(&mut self) {
        if let Some(status) = self.statuses.try_iter().last()
            && status != self.status
        {
            self.status = status;
            self.refresh();
            announce_status();
        }
    }

    fn follow_taskbar(&mut self) {
        let taskbar = icons::taskbar();
        if taskbar != self.taskbar {
            self.taskbar = taskbar;
            self.refresh();
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon.as_ref().map(|icon| icon.0).unwrap_or_default(),
            ..Default::default()
        };
        let tip = tooltip(self.status);
        for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
            *slot = unit;
        }
        data
    }

    fn load_icon(&mut self) {
        match icons::load(self.status, self.taskbar) {
            Ok(icon) => self.icon = Some(icon),
            Err(error) => tracing::warn!("cannot load the tray icon: {error}"),
        }
    }

    fn add(&mut self) {
        self.load_icon();
        let mut data = self.data();
        let shown = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool()
            || unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool();
        if !shown {
            tracing::warn!("cannot add the tray icon yet, waiting for the taskbar");
            return;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
    }

    fn refresh(&mut self) {
        self.load_icon();
        if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) }.as_bool() {
            tracing::debug!("cannot update the tray icon");
        }
    }

    fn remove(&self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::remote::{ask_monitor, ask_status, ask_update, install_update};

    fn no_updates() -> TrayUpdates {
        TrayUpdates {
            ready: Box::new(|| None),
            install: Box::new(|| false),
        }
    }

    #[test]
    fn the_menu_opens_at_the_icon() {
        let at = anchor(WPARAM(((200usize) << 16) | 1500));
        assert_eq!((at.x, at.y), (1500, 200));
        let negative = anchor(WPARAM((0xFFF6usize << 16) | 0xFF9C));
        assert_eq!((negative.x, negative.y), (-100, -10));
    }

    #[test]
    fn starts_changes_status_and_stops() {
        let mut tray = Tray::start(Box::new(|_| {}), Box::new(Vec::new), no_updates()).unwrap();
        let poster = tray.poster();
        for status in [
            RecorderStatus::Paused,
            RecorderStatus::Error,
            RecorderStatus::Recording,
        ] {
            poster.set_status(status);
        }
        tray.stop();
        poster.set_status(RecorderStatus::Paused);
    }

    #[test]
    fn another_process_can_ask_the_status_and_pause() {
        let (sent, commands) = channel();
        let mut tray = Tray::start(
            Box::new(move |command| sent.send(command).unwrap()),
            Box::new(Vec::new),
            no_updates(),
        )
        .unwrap();
        let window = HWND(tray.poster.window as *mut _);
        assert_eq!(ask_status(window), Some(RecorderStatus::Recording));
        tray.poster().set_status(RecorderStatus::Paused);
        assert_eq!(ask_monitor(window), None);
        let monitor = MonitorId("left".to_owned());
        tray.poster().set_monitor(Some(&monitor));
        assert_eq!(ask_monitor(window), Some(monitor.code()));
        for paused in [1, 0] {
            unsafe { PostMessageW(Some(window), WM_SET_PAUSED, WPARAM(paused), LPARAM(0)) }
                .unwrap();
            let command = commands.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(command, TrayCommand::SetPaused(paused != 0));
        }
        assert_eq!(ask_status(window), Some(RecorderStatus::Paused));
        tray.stop();
        assert_eq!(ask_status(window), None);
    }

    #[test]
    fn another_process_can_install_an_update() {
        let (sent, installs) = channel();
        let mut tray = Tray::start(
            Box::new(|_| {}),
            Box::new(Vec::new),
            TrayUpdates {
                ready: Box::new(|| Some("0.5.1".to_owned())),
                install: Box::new(move || sent.send(()).is_ok()),
            },
        )
        .unwrap();
        let window = HWND(tray.poster.window as *mut _);
        assert_eq!(ask_update(window).as_deref(), Some("0.5.1"));
        assert!(install_update(window));
        installs.try_recv().unwrap();
        tray.stop();
        assert_eq!(ask_update(window), None);
        assert!(!install_update(window));

        let mut tray = Tray::start(Box::new(|_| {}), Box::new(Vec::new), no_updates()).unwrap();
        let window = HWND(tray.poster.window as *mut _);
        assert_eq!(ask_update(window), None);
        assert!(!install_update(window));
        tray.stop();
    }
}
