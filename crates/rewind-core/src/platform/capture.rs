use crate::time::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MonitorId(pub String);

impl MonitorId {
    /// A number that stands for this monitor between processes; never 0.
    pub fn code(&self) -> u32 {
        let hash = self.0.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        hash.max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: MonitorId,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
    pub primary: bool,
    /// Where it starts on the desktop, to show monitors in the order they stand.
    pub left: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureTarget {
    Primary,
    Monitor(MonitorId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureOptions {
    /// `None` gives every frame that the monitor shows.
    pub max_fps: Option<u32>,
    pub cursor: bool,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            max_fps: None,
            cursor: true,
        }
    }
}

#[derive(Debug)]
pub enum CaptureEvent<F> {
    Frame { frame: F, timestamp: Timestamp },
    Resized { width: u32, height: u32 },
    Closed,
    Lost(String),
}

/// Called on a capture thread: return quickly, never block and never stop the capture from here.
pub trait CaptureSink<F>: Send {
    fn on_event(&mut self, event: CaptureEvent<F>);
}

impl<F, T: FnMut(CaptureEvent<F>) + Send> CaptureSink<F> for T {
    fn on_event(&mut self, event: CaptureEvent<F>) {
        self(event);
    }
}

pub trait Capture {
    type Frame: Send;
    type Error: std::error::Error + Send + Sync + 'static;

    fn monitors(&self) -> Result<Vec<MonitorInfo>, Self::Error>;

    fn start(
        &mut self,
        target: &CaptureTarget,
        options: CaptureOptions,
        sink: Box<dyn CaptureSink<Self::Frame>>,
    ) -> Result<(), Self::Error>;

    fn stop(&mut self);
}
