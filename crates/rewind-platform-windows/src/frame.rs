use std::ffi::c_void;

use rewind_core::platform::{
    Backdrop, Edge, FrameEvent, FrameHit, FrameLayout, FramePoint, hit_test,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
    HTLEFT, HTMAXBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, SIZE_MAXIMIZED,
    SIZE_RESTORED, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
    WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SETTINGCHANGE, WM_SIZE,
    WindowFromPoint,
};
use windows::core::{BOOL, w};

use crate::registry;

const SUBCLASS_ID: usize = 0x5245_5744;

/// Turns on the dark Acrylic backdrop, or reports `Solid` when Windows cannot show it
/// or the user turned transparency effects off.
pub fn apply_backdrop(hwnd: isize) -> Backdrop {
    let hwnd = HWND(hwnd as *mut c_void);
    let dark = BOOL::from(true);
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        )
    };
    if !transparency_enabled() {
        return Backdrop::Solid;
    }
    let kind = DWMSBT_TRANSIENTWINDOW;
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const kind).cast(),
            size_of_val(&kind) as u32,
        )
    };
    match result {
        Ok(()) => Backdrop::Acrylic,
        Err(error) => {
            tracing::info!("no Acrylic backdrop, using a solid one: {error}");
            Backdrop::Solid
        }
    }
}

fn transparency_enabled() -> bool {
    registry::read_dword(
        HKEY_CURRENT_USER,
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("EnableTransparency"),
    )
    .is_none_or(|value| value != 0)
}

/// Gives a window without a system title bar its caption, resize edges and Snap Layouts.
/// Events arrive on the window's own thread.
pub struct WindowFrame {
    hwnd: HWND,
    state: *mut State,
}

struct State {
    layout: FrameLayout,
    handler: Box<dyn FnMut(FrameEvent)>,
    hovered: bool,
    pressed: bool,
    full_screen: bool,
}

impl WindowFrame {
    pub fn install(
        hwnd: isize,
        layout: FrameLayout,
        handler: Box<dyn FnMut(FrameEvent)>,
    ) -> windows::core::Result<Self> {
        let hwnd = HWND(hwnd as *mut c_void);
        let state = Box::into_raw(Box::new(State {
            layout,
            handler,
            hovered: false,
            pressed: false,
            full_screen: false,
        }));
        let installed =
            unsafe { SetWindowSubclass(hwnd, Some(frame_proc), SUBCLASS_ID, state as usize) };
        if !installed.as_bool() {
            drop(unsafe { Box::from_raw(state) });
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self { hwnd, state })
    }

    /// A window that fills the screen has no caption and no edges.
    pub fn set_full_screen(&self, full_screen: bool) {
        unsafe { (*self.state).full_screen = full_screen };
    }

    /// Where the mouse is in the window, in pixels; `None` while it is on something else.
    pub fn pointer(&self) -> Option<(i32, i32)> {
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point) }.ok()?;
        if unsafe { WindowFromPoint(point) } != self.hwnd {
            return None;
        }
        unsafe { ScreenToClient(self.hwnd, &mut point) }
            .as_bool()
            .then_some((point.x, point.y))
    }
}

impl Drop for WindowFrame {
    fn drop(&mut self) {
        let _ = unsafe { RemoveWindowSubclass(self.hwnd, Some(frame_proc), SUBCLASS_ID) };
        drop(unsafe { Box::from_raw(self.state) });
    }
}

unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let state = unsafe { &mut *(data as *mut State) };
    let on_maximize = wparam.0 == HTMAXBUTTON as usize;
    match message {
        WM_NCHITTEST => return LRESULT(hit_code(hwnd, state, lparam) as isize),
        WM_NCMOUSEMOVE => {
            if on_maximize && !state.hovered {
                track_leave(hwnd);
            }
            state.set_hovered(on_maximize);
        }
        WM_NCMOUSELEAVE => state.set_hovered(false),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_maximize => {
            state.set_pressed(true);
            return LRESULT(0);
        }
        WM_NCLBUTTONUP if on_maximize => {
            if state.pressed {
                state.set_pressed(false);
                (state.handler)(FrameEvent::MaximizeClicked);
            }
            return LRESULT(0);
        }
        WM_SIZE if matches!(wparam.0 as u32, SIZE_MAXIMIZED | SIZE_RESTORED) => {
            (state.handler)(FrameEvent::Maximized(wparam.0 as u32 == SIZE_MAXIMIZED));
        }
        WM_SETTINGCHANGE => {
            let backdrop = apply_backdrop(hwnd.0 as isize);
            (state.handler)(FrameEvent::BackdropChanged(backdrop));
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

impl State {
    fn set_hovered(&mut self, hovered: bool) {
        if self.hovered != hovered {
            self.hovered = hovered;
            (self.handler)(FrameEvent::MaximizeHovered(hovered));
        }
        if !hovered {
            self.set_pressed(false);
        }
    }

    fn set_pressed(&mut self, pressed: bool) {
        if self.pressed != pressed {
            self.pressed = pressed;
            (self.handler)(FrameEvent::MaximizePressed(pressed));
        }
    }
}

fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE | TME_NONCLIENT,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

fn hit_code(hwnd: HWND, state: &State, lparam: LPARAM) -> u32 {
    let mut point = POINT {
        x: i32::from((lparam.0 & 0xffff) as u16 as i16),
        y: i32::from(((lparam.0 >> 16) & 0xffff) as u16 as i16),
    };
    let mut client = RECT::default();
    if !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
        || unsafe { GetClientRect(hwnd, &mut client) }.is_err()
    {
        return HTCLIENT;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let border = unsafe {
        GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    };
    let hit = hit_test(
        &state.layout,
        &FramePoint {
            x: point.x as f32,
            y: point.y as f32,
            width: client.right as f32,
            height: client.bottom as f32,
            scale: dpi as f32 / 96.0,
            border: border as f32,
            maximized: unsafe { IsZoomed(hwnd) }.as_bool(),
            full_screen: state.full_screen,
        },
    );
    match hit {
        FrameHit::Client => HTCLIENT,
        FrameHit::Caption => HTCAPTION,
        FrameHit::MaximizeButton => HTMAXBUTTON,
        FrameHit::Edge(edge) => match edge {
            Edge::Left => HTLEFT,
            Edge::Right => HTRIGHT,
            Edge::Top => HTTOP,
            Edge::Bottom => HTBOTTOM,
            Edge::TopLeft => HTTOPLEFT,
            Edge::TopRight => HTTOPRIGHT,
            Edge::BottomLeft => HTBOTTOMLEFT,
            Edge::BottomRight => HTBOTTOMRIGHT,
        },
    }
}
