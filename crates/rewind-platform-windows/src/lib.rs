#![cfg(windows)]

mod capture;

pub use capture::{CaptureError, GpuFrame, WgcCapture};
