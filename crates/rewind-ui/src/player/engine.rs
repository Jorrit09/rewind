use std::ffi::{CStr, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rewind_media::{Player, PlayerError, VideoFrame};
use rewind_platform_windows::{VideoDevice, VideoScreen, WasapiPlayback, keep_screen_on};
use slint::{BorrowedOpenGLTextureBuilder, ComponentHandle, Image, Timer, TimerMode, Weak};

use crate::ui::App;

/// Shorter waits are left to the screen, which shows one picture at a time.
const SHORTEST_WAIT: Duration = Duration::from_millis(1);
/// Well within the shortest time after which Windows can turn the screen off.
const AWAKE_EVERY: Duration = Duration::from_secs(20);

/// What takes a while to make: the graphics card may have to start its driver first.
pub struct Started {
    player: Player,
    device: VideoDevice,
}

/// Decodes a clip and draws it for the window. Lives on the UI thread.
pub struct Engine {
    pub player: Player,
    screen: Option<VideoScreen>,
    /// The picture that shows, kept to draw it again when its size on screen changes.
    shown: Option<VideoFrame>,
    size: (u32, u32),
    kept_awake: Option<Instant>,
    next_draw: Timer,
    device: VideoDevice,
}

impl Started {
    pub fn start(app: &Weak<App>) -> Result<Self, PlayerError> {
        let device = VideoDevice::open().map_err(std::io::Error::from)?;
        let asked = Arc::new(AtomicBool::new(false));
        let app = app.clone();
        let redraw = Box::new(move || {
            if asked.swap(true, Ordering::AcqRel) {
                return;
            }
            let done = asked.clone();
            let _ = app.upgrade_in_event_loop(move |app| {
                done.store(false, Ordering::Release);
                app.window().request_redraw();
            });
        });
        let player = unsafe { Player::start(device.handle(), redraw) }?;
        match WasapiPlayback::start(player.feed()) {
            Ok(output) => player.set_output(Box::new(output)),
            Err(error) => tracing::warn!("clips play without sound: {error}"),
        }
        Ok(Self { player, device })
    }
}

impl Engine {
    pub fn new(Started { player, device }: Started) -> Self {
        Self {
            player,
            screen: None,
            shown: None,
            size: (0, 0),
            kept_awake: None,
            next_draw: Timer::default(),
            device,
        }
    }

    /// Draws the picture for this moment at `size`; `None` when that already shows.
    pub fn draw(
        &mut self,
        find: &dyn Fn(&CStr) -> *const c_void,
        size: (u32, u32),
    ) -> Result<Option<Image>, PlayerError> {
        let shown = &mut self.shown;
        let next = self.player.frame();
        let fresh = next.is_some();
        if fresh {
            *shown = next;
        }
        let Some(frame) = shown.as_ref().filter(|_| fresh || self.size != size) else {
            return Ok(None);
        };
        if self.screen.is_none() {
            let screen = VideoScreen::new(&self.device, find).map_err(std::io::Error::from)?;
            self.screen = Some(screen);
        }
        let Some(screen) = &mut self.screen else {
            return Ok(None);
        };
        let texture = unsafe { screen.show(&frame.picture(), size.0, size.1) }
            .map_err(std::io::Error::from)?;
        self.size = size;
        let builder =
            unsafe { BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(texture, size.into()) };
        Ok(Some(builder.build()))
    }

    /// Has the window drawn again when the next picture is due, and no more often than that.
    pub fn plan_next_draw(&self, app: &App) {
        match self.player.next_draw() {
            None => self.next_draw.stop(),
            Some(wait) if wait <= SHORTEST_WAIT => app.window().request_redraw(),
            Some(wait) => {
                let app = app.as_weak();
                self.next_draw.start(TimerMode::SingleShot, wait, move || {
                    if let Some(app) = app.upgrade() {
                        app.window().request_redraw();
                    }
                });
            }
        }
    }

    /// Frees the pictures of a clip that is closed. Needs the OpenGL context.
    pub fn clear(&mut self) {
        self.shown = None;
        self.size = (0, 0);
        if let Some(screen) = &mut self.screen {
            screen.clear();
        }
    }

    /// Before the OpenGL context goes away.
    pub fn drop_screen(&mut self) {
        self.clear();
        self.screen = None;
    }

    /// Called while a clip plays in view, so a minimized window does not keep the screen on.
    pub fn keep_awake(&mut self) {
        if self.kept_awake.is_none_or(|at| at.elapsed() >= AWAKE_EVERY) {
            self.kept_awake = Some(Instant::now());
            keep_screen_on();
        }
    }

    pub fn is_lost(&self) -> bool {
        self.device.is_lost()
    }
}
