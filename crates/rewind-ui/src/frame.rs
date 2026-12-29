use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rewind_core::platform::{Backdrop, FrameEvent, FrameLayout};
use rewind_platform_windows::{WindowFrame, apply_backdrop};
use slint::platform::WindowEvent;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Icon, Window, WindowAttributes};
use slint::{ComponentHandle, PhysicalPosition, Timer, Weak};

use crate::ui::{App, Playback, Theme};

const ICON_RESOURCE: u16 = 1;

pub fn window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    let icon = Icon::from_resource(ICON_RESOURCE, None)
        .inspect_err(|error| tracing::warn!("no window icon: {error}"))
        .ok();
    attributes
        .with_undecorated_shadow(true)
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon)
}

pub type Frame = Rc<RefCell<Option<WindowFrame>>>;

/// Once the window exists, puts the Acrylic backdrop behind it and lets Windows handle
/// its caption, resize edges and Snap Layouts.
pub fn attach_when_shown(app: &App) -> Frame {
    let frame = Frame::default();
    let weak = app.as_weak();
    let slot = frame.clone();
    app.global::<Playback>().on_show_full_screen({
        let app = app.as_weak();
        let frame = Rc::downgrade(&frame);
        move |on| {
            if let Some(app) = app.upgrade() {
                app.window().set_fullscreen(on);
            }
            if let Some(frame) = frame.upgrade()
                && let Some(frame) = frame.borrow().as_ref()
            {
                frame.set_full_screen(on);
            }
        }
    });
    app.global::<Playback>().on_refresh_pointer({
        let app = app.as_weak();
        let frame = Rc::downgrade(&frame);
        move || {
            let app = app.clone();
            let frame = frame.clone();
            Timer::single_shot(Duration::ZERO, move || {
                if let (Some(app), Some(frame)) = (app.upgrade(), frame.upgrade()) {
                    refresh_pointer(&app, &frame);
                }
            });
        }
    });
    let spawned = slint::spawn_local(async move {
        let Some(app) = weak.upgrade() else {
            return;
        };
        match app.window().winit_window().await {
            Ok(window) => *slot.borrow_mut() = attach(&app, &window),
            Err(error) => tracing::warn!("no window to add the frame to: {error}"),
        }
    });
    if let Err(error) = spawned {
        tracing::warn!("cannot wait for the window: {error}");
    }
    frame
}

/// Slint only looks at the shape of the pointer when the mouse moves.
fn refresh_pointer(app: &App, frame: &Frame) {
    let pointer = frame.borrow().as_ref().and_then(WindowFrame::pointer);
    if let Some((x, y)) = pointer {
        let window = app.window();
        let position = PhysicalPosition::new(x, y).to_logical(window.scale_factor());
        window.dispatch_event(WindowEvent::PointerMoved { position });
    }
}

/// Shows the window over the others, also when it is minimized.
pub fn bring_to_front(app: &Weak<App>) {
    let _ = app.upgrade_in_event_loop(|app| {
        app.window().set_minimized(false);
        app.window().with_winit_window(Window::focus_window);
    });
}

fn attach(app: &App, window: &Window) -> Option<WindowFrame> {
    let hwnd = hwnd(window)?;
    app.set_acrylic(apply_backdrop(hwnd) == Backdrop::Acrylic);
    let theme = app.global::<Theme>();
    let layout = FrameLayout {
        caption_height: theme.get_title_bar_height(),
        button_width: theme.get_caption_button_width(),
        button_height: theme.get_caption_button_height(),
    };
    let weak = app.as_weak();
    WindowFrame::install(hwnd, layout, Box::new(move |event| on_event(&weak, event)))
        .inspect_err(|error| tracing::warn!("cannot add the window frame: {error}"))
        .ok()
}

fn hwnd(window: &Window) -> Option<isize> {
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(win32)) => Some(win32.hwnd.get()),
        other => {
            tracing::warn!("no window handle: {other:?}");
            None
        }
    }
}

fn on_event(app: &Weak<App>, event: FrameEvent) {
    let app = app.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(app) = app.upgrade() else {
            return;
        };
        match event {
            FrameEvent::MaximizeHovered(hovered) => app.set_maximize_hovered(hovered),
            FrameEvent::MaximizePressed(pressed) => app.set_maximize_pressed(pressed),
            FrameEvent::MaximizeClicked => {
                let window = app.window();
                window.set_maximized(!window.is_maximized());
            }
            FrameEvent::Maximized(maximized) => app.set_window_maximized(maximized),
            FrameEvent::BackdropChanged(backdrop) => app.set_acrylic(backdrop == Backdrop::Acrylic),
        }
    });
}
