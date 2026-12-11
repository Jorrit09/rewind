#![cfg(windows)]

mod capture;
mod gpu;

pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use gpu::encoder_gpu;
