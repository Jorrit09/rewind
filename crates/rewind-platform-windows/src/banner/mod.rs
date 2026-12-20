mod chime;
mod paint;

use std::cell::RefCell;
use std::io;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rewind_core::banner::{BannerKind, BannerMessage};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, HWND_TOPMOST, KillTimer,
    PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::win::MessageThread;
use chime::Chimes;
use paint::{EDGE, Painter, SHADOW_MARGIN};

const FADE_IN: Duration = Duration::from_millis(120);
const HOLD: Duration = Duration::from_millis(2200);
const HOLD_SETUP: Duration = Duration::from_millis(6000);
const FADE_OUT: Duration = Duration::from_millis(350);
const FRAME: u32 = 15;
const TIMER: usize = 1;
const WM_SHOW: u32 = WM_APP + 1;
const BASE_DPI: f32 = 96.0;

/// A small notice in the top right corner that never takes focus and never shows up in captures.
pub struct Banner {
    thread: MessageThread,
    poster: BannerPoster,
}

#[derive(Clone)]
pub struct BannerPoster {
    messages: Sender<BannerMessage>,
    window: isize,
}

struct State {
    window: HWND,
    painter: Painter,
    messages: Receiver<BannerMessage>,
    shown: Option<Shown>,
    chimes: Chimes,
}

struct Shown {
    since: Instant,
    hold: Duration,
    position: POINT,
    size: SIZE,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl Banner {
    pub fn start() -> io::Result<Self> {
        let (messages, queue) = channel();
        let (created, window) = channel();
        let thread = MessageThread::start(
            "banner",
            move || {
                unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
                let painter = Painter::new().map_err(|e| e.message())?;
                let window = create_window().map_err(|e| e.message())?;
                if let Err(error) =
                    unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) }
                {
                    tracing::warn!("the banner may show up in clips: {error}");
                }
                let _ = created.send(window.0 as isize);
                STATE.set(Some(State {
                    window,
                    painter,
                    messages: queue,
                    shown: None,
                    chimes: Chimes::new(),
                }));
                Ok(window)
            },
            |_| {},
            |window| {
                STATE.set(None);
                let _ = unsafe { DestroyWindow(window) };
            },
        )
        .map_err(io::Error::other)?;
        let window = window.recv().map_err(io::Error::other)?;
        Ok(Self {
            thread,
            poster: BannerPoster { messages, window },
        })
    }

    pub fn poster(&self) -> BannerPoster {
        self.poster.clone()
    }

    pub fn stop(&mut self) {
        self.thread.stop();
    }
}

impl BannerPoster {
    pub fn show(&self, message: BannerMessage) {
        if self.messages.send(message).is_err() {
            return;
        }
        let window = HWND(self.window as *mut _);
        if let Err(error) = unsafe { PostMessageW(Some(window), WM_SHOW, WPARAM(0), LPARAM(0)) } {
            tracing::debug!("the banner is gone: {error}");
        }
    }
}

fn create_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = w!("RewindBanner");
    let description = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: class,
        ..Default::default()
    };
    unsafe { RegisterClassW(&description) };
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Rewind"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_SHOW => {
            with_state(State::show);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER => {
            with_state(State::tick);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn with_state(action: impl FnOnce(&mut State)) {
    STATE.with(|state| {
        if let Ok(mut state) = state.try_borrow_mut()
            && let Some(state) = state.as_mut()
        {
            action(state);
        }
    });
}

impl State {
    fn show(&mut self) {
        let Some(message) = self.messages.try_iter().last() else {
            return;
        };
        self.chimes.play_if_hidden(message.kind);
        let Some((scale, right, top)) = place() else {
            tracing::warn!("cannot find the monitor for the banner");
            return;
        };
        let size = match self.painter.paint(&message, scale) {
            Ok(size) => size,
            Err(error) => {
                tracing::warn!("cannot draw the banner: {error}");
                self.hide();
                return;
            }
        };
        let margin = |dips: f32| (dips * scale).round() as i32;
        let position = POINT {
            x: right - margin(EDGE - SHADOW_MARGIN) - size.cx,
            y: top + margin(EDGE - SHADOW_MARGIN),
        };
        let now = Instant::now();
        let since = match &self.shown {
            Some(_) => now.checked_sub(FADE_IN).unwrap_or(now),
            None => now,
        };
        let shown = Shown {
            since,
            hold: hold(message.kind),
            position,
            size,
        };
        let alpha = shown.alpha(now).unwrap_or(0);
        if self.update(&shown, alpha) {
            unsafe {
                let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                SetTimer(Some(self.window), TIMER, FRAME, None);
            }
            self.shown = Some(shown);
        }
    }

    fn tick(&mut self) {
        let Some(shown) = &self.shown else {
            let _ = unsafe { KillTimer(Some(self.window), TIMER) };
            return;
        };
        match shown.alpha(Instant::now()) {
            Some(alpha) => {
                self.update(shown, alpha);
            }
            None => self.hide(),
        }
    }

    fn hide(&mut self) {
        self.shown = None;
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER);
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }

    fn update(&self, shown: &Shown, alpha: u8) -> bool {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let updated = unsafe {
            UpdateLayeredWindow(
                self.window,
                None,
                Some(&shown.position),
                Some(&shown.size),
                Some(self.painter.dc()),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        if let Err(error) = &updated {
            tracing::warn!("cannot show the banner: {error}");
        }
        updated.is_ok()
    }
}

impl Shown {
    fn alpha(&self, now: Instant) -> Option<u8> {
        fade(now.saturating_duration_since(self.since), self.hold)
    }
}

fn hold(kind: BannerKind) -> Duration {
    match kind {
        BannerKind::Setup => HOLD_SETUP,
        BannerKind::Saved | BannerKind::Failed => HOLD,
    }
}

fn fade(elapsed: Duration, hold: Duration) -> Option<u8> {
    let level = if elapsed < FADE_IN {
        elapsed.as_secs_f32() / FADE_IN.as_secs_f32()
    } else if elapsed < FADE_IN + hold {
        1.0
    } else if elapsed < FADE_IN + hold + FADE_OUT {
        1.0 - (elapsed - FADE_IN - hold).as_secs_f32() / FADE_OUT.as_secs_f32()
    } else {
        return None;
    };
    Some((level.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The scale and top right corner of the work area on the monitor the user is looking at.
fn place() -> Option<(f32, i32, i32)> {
    let monitor = unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let (mut dpi, mut unused) = (0, 0);
    let scale = match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) }
    {
        Ok(()) if dpi > 0 => dpi as f32 / BASE_DPI,
        _ => 1.0,
    };
    Some((scale, info.rcWork.right, info.rcWork.top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewind_core::banner::SaveFailure;

    #[test]
    fn fades_in_holds_and_fades_out() {
        for hold in [HOLD, HOLD_SETUP] {
            assert_eq!(fade(Duration::ZERO, hold), Some(0));
            assert_eq!(fade(FADE_IN, hold), Some(255));
            assert_eq!(fade(FADE_IN + hold / 2, hold), Some(255));
            let halfway = fade(FADE_IN + hold + FADE_OUT / 2, hold).unwrap();
            assert!((100..160).contains(&halfway));
            assert_eq!(fade(FADE_IN + hold + FADE_OUT, hold), None);
        }
    }

    #[test]
    fn things_to_fix_stay_up_longer() {
        assert!(hold(BannerKind::Setup) > hold(BannerKind::Failed));
        assert_eq!(hold(BannerKind::Saved), hold(BannerKind::Failed));
    }

    #[test]
    fn paints_every_kind_of_message() {
        let mut painter = Painter::new().unwrap();
        for message in [
            BannerMessage::saved(Some("Rocket League"), Duration::from_secs(45)),
            BannerMessage::saved(Some(&"A very long game name ".repeat(10)), Duration::ZERO),
            BannerMessage::failed(SaveFailure::DiskFull),
            BannerMessage::no_hotkey(),
            BannerMessage::hotkey_taken("Ctrl+Shift+F12"),
            BannerMessage::settings_error(&"line 3: invalid value ".repeat(8)),
            BannerMessage::settings_applied(),
        ] {
            for scale in [1.0, 1.5] {
                let size = painter.paint(&message, scale).unwrap();
                assert!(size.cx > 0 && size.cy > 0);
            }
        }
    }

    #[test]
    fn starts_shows_and_stops() {
        let mut banner = Banner::start().unwrap();
        banner
            .poster()
            .show(BannerMessage::saved(None, Duration::from_secs(1)));
        banner.stop();
        banner
            .poster()
            .show(BannerMessage::saved(None, Duration::from_secs(1)));
    }
}
