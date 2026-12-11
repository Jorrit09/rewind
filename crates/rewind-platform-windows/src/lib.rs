#![cfg(windows)]

mod audio;
mod capture;
mod event;
mod gpu;

pub use audio::{AudioError, WasapiAudio};
pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use gpu::encoder_gpu;
