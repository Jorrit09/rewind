use std::sync::Arc;
use std::time::Duration;

use rewind_core::platform::{CaptureOptions, CaptureSink};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{HSTRING, Interface, Result, factory};

use super::device::{RemovalWatch, create_for_monitor};
use super::frames::{BUFFERS, Frames, PIXEL_FORMAT};
use super::texture::GpuFrame;

const SESSION_CLASS: &str = "Windows.Graphics.Capture.GraphicsCaptureSession";

pub(super) fn is_supported() -> bool {
    has_session_property("IsBorderRequired")
        && GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

fn has_session_property(name: &str) -> bool {
    ApiInformation::IsPropertyPresent(&HSTRING::from(SESSION_CLASS), &HSTRING::from(name))
        .unwrap_or(false)
}

pub(super) struct Session {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
    closed_token: i64,
    frames: Arc<Frames>,
    _removal: RemovalWatch,
}

impl Session {
    pub fn start(
        monitor: HMONITOR,
        options: CaptureOptions,
        sink: Box<dyn CaptureSink<GpuFrame>>,
    ) -> Result<Self> {
        let device = create_for_monitor(monitor)?;
        let dxgi: IDXGIDevice = device.cast()?;
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;

        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            PIXEL_FORMAT,
            BUFFERS,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsBorderRequired(false)?;
        session.SetIsCursorCaptureEnabled(options.cursor)?;
        if let Some(interval) = update_interval(options.max_fps) {
            if has_session_property("MinUpdateInterval") {
                session.SetMinUpdateInterval(TimeSpan::from(interval))?;
            } else {
                tracing::debug!("this Windows version cannot cap the capture frame rate");
            }
        }

        let frames = Arc::new(Frames::new(sink, device.clone(), winrt_device, size)?);
        let frame_token = pool.FrameArrived(&TypedEventHandler::new({
            let frames = frames.clone();
            move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
                if let Ok(pool) = pool.ok() {
                    frames.arrived(pool);
                }
                Ok(())
            }
        }))?;
        let closed_token = item.Closed(&TypedEventHandler::new({
            let frames = frames.clone();
            move |_, _| {
                frames.closed();
                Ok(())
            }
        }))?;
        let removal = RemovalWatch::start(&device, {
            let frames = frames.clone();
            move || frames.lost("the graphics device was removed".to_owned())
        })?;

        let session = Self {
            item,
            pool,
            session,
            frame_token,
            closed_token,
            frames,
            _removal: removal,
        };
        session.session.StartCapture()?;
        Ok(session)
    }

    pub fn is_running(&self) -> bool {
        self.frames.is_running()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.frames.stop();
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn update_interval(max_fps: Option<u32>) -> Option<Duration> {
    let fps = max_fps.filter(|&fps| fps > 0)?;
    Some(Duration::from_secs(1) / (fps + fps.div_ceil(10)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rate_cap_leaves_room_for_jitter() {
        assert_eq!(update_interval(None), None);
        assert_eq!(update_interval(Some(0)), None);
        assert_eq!(update_interval(Some(60)), Some(Duration::from_secs(1) / 66));
        assert_eq!(update_interval(Some(10)), Some(Duration::from_secs(1) / 11));
        assert!(update_interval(Some(1)).is_some_and(|d| d < Duration::from_secs(1)));
    }
}
