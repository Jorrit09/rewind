use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use windows::core::Result;

pub(crate) struct Apartment {
    joined: bool,
}

impl Apartment {
    pub fn multi_threaded() -> Result<Self> {
        Self::enter(COINIT_MULTITHREADED)
    }

    pub fn single_threaded() -> Result<Self> {
        Self::enter(COINIT_APARTMENTTHREADED)
    }

    fn enter(model: COINIT) -> Result<Self> {
        let result = unsafe { CoInitializeEx(None, model) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { joined: false });
        }
        result.ok()?;
        Ok(Self { joined: true })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.joined {
            unsafe { CoUninitialize() };
        }
    }
}
