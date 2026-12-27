use rewind_core::platform::{GpuInfo, GpuVendor};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter,
    IDXGIAdapter1, IDXGIFactory1,
};
use windows::core::Interface;

pub fn encoder_gpu() -> Option<GpuInfo> {
    encoder_adapter().map(|(_, info)| info)
}

/// The card Rewind records with, or else the first card of a PC that has no such card.
pub fn graphics_card() -> Option<GpuInfo> {
    encoder_gpu().or_else(|| find_adapter(|_| true).map(|(_, info)| info))
}

pub(crate) fn encoder_adapter() -> Option<(IDXGIAdapter, GpuInfo)> {
    find_adapter(|gpu| gpu.vendor.has_hardware_encoder())
}

fn find_adapter(suits: impl Fn(&GpuInfo) -> bool) -> Option<(IDXGIAdapter, GpuInfo)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .find_map(|adapter: IDXGIAdapter1| {
            let desc = unsafe { adapter.GetDesc1() }.ok()?;
            let info = describe(&desc).filter(&suits)?;
            Some((adapter.cast().ok()?, info))
        })
}

fn describe(desc: &DXGI_ADAPTER_DESC1) -> Option<GpuInfo> {
    if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
        return None;
    }
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    Some(GpuInfo {
        vendor: GpuVendor::from_pci_id(desc.VendorId),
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
    fn software_adapters_are_skipped() {
        let nvidia = describe(&desc(0x10DE, 0, "NVIDIA GeForce RTX 4070 SUPER")).unwrap();
        assert_eq!(nvidia.vendor, GpuVendor::Nvidia);
        assert_eq!(nvidia.name, "NVIDIA GeForce RTX 4070 SUPER");
        let intel = describe(&desc(0x8086, 0, "Intel(R) UHD Graphics 770")).unwrap();
        assert_eq!(intel.vendor, GpuVendor::Intel);
        assert!(describe(&desc(0x10DE, DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, "x")).is_none());
    }
}
