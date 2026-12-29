mod gl;
mod hdr;
mod screen;

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::System::Power::{
    ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::core::{Interface, Result};

pub use screen::VideoScreen;

use crate::capture::create_for_video;

/// The graphics card that decodes clips and draws them.
pub struct VideoDevice(ID3D11Device);

// Direct3D 11 devices take calls from any thread.
unsafe impl Send for VideoDevice {}
unsafe impl Sync for VideoDevice {}

impl VideoDevice {
    pub fn open() -> Result<Self> {
        create_for_video(None).map(Self)
    }

    /// A new reference to the `ID3D11Device`, which whoever takes it has to release.
    pub fn handle(&self) -> *mut c_void {
        self.0.clone().into_raw()
    }

    /// True once the graphics driver was reset or updated, after which nothing works any more.
    pub fn is_lost(&self) -> bool {
        unsafe { self.0.GetDeviceRemovedReason() }.is_err()
    }
}

/// Starts the time over after which Windows turns the screen off.
pub fn keep_screen_on() {
    unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
}
