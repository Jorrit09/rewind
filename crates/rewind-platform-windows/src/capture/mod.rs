mod device;
mod frames;
mod late;
mod monitors;
mod session;
mod texture;

use rewind_core::platform::{
    Capture, CaptureOptions, CaptureSink, CaptureTarget, MonitorId, MonitorInfo,
};
use windows::Win32::Graphics::Gdi::HMONITOR;

pub(crate) use device::create_for_video;
pub use texture::GpuFrame;

use crate::com::keep_loaded;
use session::Session;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen capture without a border needs Windows 11")]
    Unsupported,
    #[error("monitor {0} was not found")]
    MonitorNotFound(String),
    #[error("capture is already running")]
    AlreadyRunning,
    #[error("screen capture failed: {0}")]
    Platform(#[from] windows::core::Error),
}

pub(crate) fn monitor_id(handle: HMONITOR) -> Option<MonitorId> {
    monitors::list()
        .into_iter()
        .find(|d| d.handle == handle)
        .map(|d| d.info.id)
}

#[derive(Default)]
pub struct WgcCapture {
    session: Option<Session>,
}

impl Capture for WgcCapture {
    type Frame = GpuFrame;
    type Error = CaptureError;

    fn monitors(&self) -> Result<Vec<MonitorInfo>, Self::Error> {
        Ok(monitors::list().into_iter().map(|d| d.info).collect())
    }

    fn start(
        &mut self,
        target: &CaptureTarget,
        options: CaptureOptions,
        sink: Box<dyn CaptureSink<Self::Frame>>,
    ) -> Result<(), Self::Error> {
        if self.session.as_ref().is_some_and(Session::is_running) {
            return Err(CaptureError::AlreadyRunning);
        }
        self.stop();
        keep_loaded();
        if !session::is_supported() {
            return Err(CaptureError::Unsupported);
        }
        let monitor = monitors::resolve(target)?;
        self.session = Some(Session::start(monitor, options, sink)?);
        Ok(())
    }

    fn stop(&mut self) {
        self.session = None;
    }
}
