use std::thread::JoinHandle;

use windows::Win32::Foundation::{E_FAIL, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11Device4, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
use windows::core::{Interface, Result};

use crate::event::OwnedEvent;
use crate::gpu::encoder_adapter;

pub(super) fn create_for_monitor(monitor: HMONITOR) -> Result<ID3D11Device> {
    let adapter = encoder_adapter()
        .map(|(adapter, _)| adapter)
        .or_else(|| adapter_for(monitor));
    create_for_video(adapter.as_ref())
}

pub(super) fn create_for_encoder() -> Result<ID3D11Device> {
    let (adapter, _) = encoder_adapter().ok_or_else(windows::core::Error::empty)?;
    create_for_video(Some(&adapter))
}

pub(crate) fn create_for_video(adapter: Option<&IDXGIAdapter>) -> Result<ID3D11Device> {
    let device = create(adapter, D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
        .or_else(|_| create(adapter, D3D11_CREATE_DEVICE_FLAG(0)))?;
    let multithread: ID3D11Multithread = device.cast()?;
    let _ = unsafe { multithread.SetMultithreadProtected(true) };
    Ok(device)
}

fn adapter_for(monitor: HMONITOR) -> Option<IDXGIAdapter> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters(i) }.ok())
        .find(|adapter| {
            (0..)
                .map_while(|i| unsafe { adapter.EnumOutputs(i) }.ok())
                .any(|output| unsafe { output.GetDesc() }.is_ok_and(|d| d.Monitor == monitor))
        })
}

fn create(adapter: Option<&IDXGIAdapter>, extra: D3D11_CREATE_DEVICE_FLAG) -> Result<ID3D11Device> {
    let driver = if adapter.is_some() {
        D3D_DRIVER_TYPE_UNKNOWN
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            adapter,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | extra,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(windows::core::Error::empty)
}

pub(super) struct RemovalWatch {
    device: ID3D11Device4,
    cookie: u32,
    stop: OwnedEvent,
    thread: Option<JoinHandle<OwnedEvent>>,
}

impl RemovalWatch {
    pub fn start(
        device: &ID3D11Device,
        on_removed: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let device: ID3D11Device4 = device.cast()?;
        let removed = OwnedEvent::new(false)?;
        let stop = OwnedEvent::new(true)?;
        let removed_handle = removed.handle();
        let handles = [removed.handle().0 as usize, stop.handle().0 as usize];
        let thread = std::thread::Builder::new()
            .name("capture-device-watch".to_owned())
            .spawn(move || {
                let handles = handles.map(|h| HANDLE(h as *mut _));
                let result = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if result == WAIT_OBJECT_0 {
                    on_removed();
                }
                removed
            });
        let thread = thread.map_err(|e| windows::core::Error::new(E_FAIL, e.to_string()))?;
        let cookie = match unsafe { device.RegisterDeviceRemovedEvent(removed_handle) } {
            Ok(cookie) => cookie,
            Err(e) => {
                stop.set();
                let _ = thread.join();
                return Err(e);
            }
        };

        Ok(Self {
            device,
            cookie,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for RemovalWatch {
    fn drop(&mut self) {
        unsafe { self.device.UnregisterDeviceRemoved(self.cookie) };
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub(super) fn warp_device() -> ID3D11Device {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .ok()
        .and(device)
        .expect("WARP device")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn dropping_the_watch_stops_it_without_reporting() {
        let removed = Arc::new(AtomicBool::new(false));
        let watch = RemovalWatch::start(&warp_device(), {
            let removed = removed.clone();
            move || removed.store(true, Ordering::SeqCst)
        })
        .unwrap();

        let started = Instant::now();
        drop(watch);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!removed.load(Ordering::SeqCst));
    }
}
