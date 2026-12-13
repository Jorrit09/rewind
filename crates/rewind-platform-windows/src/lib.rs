#![cfg(windows)]

mod audio;
mod banner;
mod capture;
mod clock;
mod event;
mod fatal;
mod games;
mod gpu;
mod hotkeys;
mod instance;
mod shutdown;
mod system_events;
mod thread;
mod usage;
mod win;

pub use audio::{AudioError, WasapiAudio};
pub use banner::{Banner, BannerPoster};
pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use clock::{local_time, now};
pub use fatal::on_fatal_exception;
pub use games::{GameDetectorError, WinGameDetector};
pub use gpu::encoder_gpu;
pub use hotkeys::WinHotkeys;
pub use instance::{InstanceLock, single_instance};
pub use shutdown::{on_console_stop, stop_finished};
pub use system_events::SystemEvents;
pub use thread::enter_background_mode;
pub use usage::{ProcessUsage, process_usage};
