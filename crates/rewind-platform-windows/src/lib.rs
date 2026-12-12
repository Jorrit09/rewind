#![cfg(windows)]

mod audio;
mod capture;
mod clock;
mod event;
mod games;
mod gpu;
mod hotkeys;
mod shutdown;
mod thread;
mod usage;
mod win;

pub use audio::{AudioError, WasapiAudio};
pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use clock::{local_time, now};
pub use games::{GameDetectorError, WinGameDetector};
pub use gpu::encoder_gpu;
pub use hotkeys::WinHotkeys;
pub use shutdown::{console_stop_finished, on_console_stop};
pub use thread::enter_background_mode;
pub use usage::{ProcessUsage, process_usage};
