use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::Result;

use crate::win::OwnedHandle;

pub(crate) struct OwnedEvent(OwnedHandle);

// Event handles can be waited on and signalled from any thread.
unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    pub fn new(manual_reset: bool) -> Result<Self> {
        unsafe { CreateEventW(None, manual_reset, false, None) }.map(|h| Self(OwnedHandle(h)))
    }

    pub fn handle(&self) -> HANDLE {
        self.0.0
    }

    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.0.0) };
    }
}
