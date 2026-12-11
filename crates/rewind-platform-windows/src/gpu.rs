use rewind_core::platform::{GpuInfo, GpuVendor};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter,
    IDXGIAdapter1, IDXGIFactory1,
};
use windows::core::Interface;

pub fn encoder_gpu() -> Option<GpuInfo> {
    encoder_adapter().map(|(_, info)| info)
}

pub(crate) fn encoder_adapter() -> Option<(IDXGIAdapter, GpuInfo)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .find_map(|adapter: IDXGIAdapter1| {
            let desc = unsafe { adapter.GetDesc1() }.ok()?;
            let info = describe(&desc)?;
            Some((adapter.cast().ok()?, info))
        })
}

fn describe(desc: &DXGI_ADAPTER_DESC1) -> Option<GpuInfo> {
    let vendor = GpuVendor::from_pci_id(desc.VendorId);
    let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    if software || !vendor.has_hardware_encoder() {
        return None;
    }
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    Some(GpuInfo {
        vendor,
        name: String::from_utf16_lossy(&desc.Description[..end]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(vendor: u32, flags: u32, name: &str) -> DXGI_ADAPTER_DESC1 {
        let mut desc = DXGI_ADAPTER_DESC1 {
            VendorId: vendor,
            Flags: flags,
            ..Default::default()
        };
        for (slot, c) in desc.Description.iter_mut().zip(name.encode_utf16()) {
            *slot = c;
        }
        desc
    }

    #[test]
    fn only_hardware_encoders_are_picked() {
        let nvidia = describe(&desc(0x10DE, 0, "NVIDIA GeForce RTX 4070 SUPER")).unwrap();
        assert_eq!(nvidia.vendor, GpuVendor::Nvidia);
        assert_eq!(nvidia.name, "NVIDIA GeForce RTX 4070 SUPER");
        assert!(describe(&desc(0x1002, 0, "AMD Radeon")).is_some());
        assert!(describe(&desc(0x8086, 0, "Intel UHD 770")).is_none());
        assert!(describe(&desc(0x10DE, DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, "x")).is_none());
    }
}
