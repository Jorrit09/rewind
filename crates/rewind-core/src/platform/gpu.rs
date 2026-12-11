use std::ffi::c_void;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other(u32),
}

impl GpuVendor {
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            other => Self::Other(other),
        }
    }

    pub fn has_hardware_encoder(self) -> bool {
        matches!(self, Self::Nvidia | Self::Amd)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
}

/// A frame in GPU memory, handed to encoders without copying.
///
/// # Safety
///
/// On Windows, `texture_handle` must be an `ID3D11Texture2D` in `DXGI_FORMAT_B8G8R8A8_UNORM` of
/// `width` x `height`, valid while `self` lives. `device_handle` must be a new reference, owned by
/// the caller, to the multithread-protected `ID3D11Device` that created the texture.
pub unsafe trait GpuSurface: Send + 'static {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn texture_handle(&self) -> *mut c_void;
    fn device_handle(&self) -> *mut c_void;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_from_pci_ids() {
        assert_eq!(GpuVendor::from_pci_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_id(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_id(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_id(0x1414), GpuVendor::Other(0x1414));
        assert!(GpuVendor::Nvidia.has_hardware_encoder());
        assert!(!GpuVendor::Intel.has_hardware_encoder());
    }
}
