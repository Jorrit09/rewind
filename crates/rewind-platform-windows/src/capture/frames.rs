use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rewind_core::frame_limit::FrameLimit;
use rewind_core::platform::{CaptureEvent, CaptureSink};
use rewind_core::time::{TICKS_PER_SECOND, Timestamp};
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::core::{Interface, Result};

use super::texture::{GpuFrame, TexturePool};

pub(super) const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// One of them may be waiting as [`State::skipped`].
pub(super) const BUFFERS: i32 = 3;

/// Windows sometimes gives two frames the same time. The clip's 1/90000 s clock must still tell them apart.
const MIN_STEP: Duration = Duration::from_millis(1);

/// How long the screen has to stand still before a skipped frame is used after all.
const STANDS_STILL: Duration = Duration::from_millis(100);

struct AgileDevice(IDirect3DDevice);

// Devices made by CreateDirect3D11DeviceFromDXGIDevice are agile.
unsafe impl Send for AgileDevice {}

/// A frame that came too soon after the one before it.
struct Skipped {
    frame: Direct3D11CaptureFrame,
    since: Instant,
}

impl Drop for Skipped {
    fn drop(&mut self) {
        let _ = self.frame.Close();
    }
}

struct State {
    sink: Option<Box<dyn CaptureSink<GpuFrame>>>,
    device: ID3D11Device,
    winrt_device: AgileDevice,
    pool: TexturePool,
    size: SizeInt32,
    last_time: Option<Timestamp>,
    dropped: u64,
    running: bool,
    limit: Option<FrameLimit>,
    /// Kept for when nothing comes after it: a still screen must be recorded as it looks.
    skipped: Option<Skipped>,
    nothing_skipped: bool,
}

pub(super) struct Frames {
    state: Mutex<State>,
    changed: Condvar,
}

impl Frames {
    pub fn new(
        sink: Box<dyn CaptureSink<GpuFrame>>,
        device: ID3D11Device,
        winrt_device: IDirect3DDevice,
        size: SizeInt32,
        max_fps: Option<u32>,
    ) -> Result<Self> {
        let pool = TexturePool::new(device.clone(), unsafe { device.GetImmediateContext()? });
        let state = State {
            sink: Some(sink),
            device,
            winrt_device: AgileDevice(winrt_device),
            pool,
            size,
            last_time: None,
            dropped: 0,
            running: true,
            limit: max_fps.map(|fps| FrameLimit::new(fps, TICKS_PER_SECOND as f64)),
            skipped: None,
            nothing_skipped: false,
        };
        Ok(Self {
            state: Mutex::new(state),
            changed: Condvar::new(),
        })
    }

    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    pub fn stop(&self) {
        let sink = {
            let mut state = self.lock();
            state.running = false;
            state.skipped = None;
            state.sink.take()
        };
        self.changed.notify_all();
        drop(sink);
    }

    /// Hands over skipped frames once the screen stands still, until the capture stops.
    pub fn hand_over_late(&self) {
        let mut state = self.lock();
        loop {
            state.nothing_skipped = true;
            state = self
                .changed
                .wait_while(state, |s| s.running && s.skipped.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            state.nothing_skipped = false;
            state = self
                .changed
                .wait_timeout_while(state, STANDS_STILL, |s| s.running)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            if !state.running {
                return;
            }
            let late = state
                .skipped
                .take_if(|skipped| skipped.since.elapsed() >= STANDS_STILL);
            if let Some(late) = late
                && let Err(e) = state.hand_over_skipped(&late.frame)
            {
                state.lose(&e);
            }
        }
    }

    pub fn closed(&self) {
        self.finish(CaptureEvent::Closed);
    }

    pub fn lost(&self, reason: String) {
        self.finish(CaptureEvent::Lost(reason));
    }

    pub fn arrived(&self, pool: &Direct3D11CaptureFramePool) {
        let mut state = self.lock();
        if !state.running {
            return;
        }
        if let Err(e) = state.next_frame(pool) {
            state.lose(&e);
        }
        let wake = !state.running || (state.nothing_skipped && state.skipped.is_some());
        drop(state);
        if wake {
            self.changed.notify_all();
        }
    }

    fn finish(&self, event: CaptureEvent<GpuFrame>) {
        let mut state = self.lock();
        if state.running {
            state.running = false;
            state.skipped = None;
            state.emit(event);
        }
        drop(state);
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn emit(&mut self, event: CaptureEvent<GpuFrame>) {
        if let Some(sink) = &mut self.sink {
            sink.on_event(event);
        }
    }

    fn lose(&mut self, error: &windows::core::Error) {
        self.running = false;
        self.skipped = None;
        self.emit(CaptureEvent::Lost(error.to_string()));
    }

    fn next_frame(&mut self, pool: &Direct3D11CaptureFramePool) -> Result<()> {
        let Ok(frame) = pool.TryGetNextFrame() else {
            return Ok(());
        };
        let size = frame.ContentSize()?;
        if size != self.size {
            self.size = size;
            self.skipped = None;
            pool.Recreate(&self.winrt_device.0, PIXEL_FORMAT, BUFFERS, size)?;
            let (width, height) = (size.Width.max(0) as u32, size.Height.max(0) as u32);
            self.emit(CaptureEvent::Resized { width, height });
            return frame.Close();
        }

        let timestamp = to_timestamp(frame.SystemRelativeTime()?);
        if let Some(limit) = &mut self.limit
            && !limit.keep(timestamp.ticks() as f64)
        {
            self.skipped = Some(Skipped {
                frame,
                since: Instant::now(),
            });
            return Ok(());
        }
        self.skipped = None;
        self.hand_over(&frame, timestamp)?;
        frame.Close()
    }

    fn hand_over_skipped(&mut self, frame: &Direct3D11CaptureFrame) -> Result<()> {
        let Some(due) = self.limit.as_mut().and_then(FrameLimit::fill) else {
            return Ok(());
        };
        self.hand_over(frame, Timestamp::from_ticks(due as u64))
    }

    fn hand_over(&mut self, frame: &Direct3D11CaptureFrame, timestamp: Timestamp) -> Result<()> {
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };

        let copied = self.pool.copy(&texture, &desc)?;
        unsafe { self.device.GetDeviceRemovedReason()? };

        match copied {
            Some(frame) => {
                let timestamp = after(self.last_time, timestamp);
                self.last_time = Some(timestamp);
                self.emit(CaptureEvent::Frame { frame, timestamp });
            }
            None => {
                self.dropped += 1;
                if self.dropped.is_power_of_two() {
                    tracing::warn!(
                        dropped = self.dropped,
                        "frames dropped, all capture textures are in use"
                    );
                }
            }
        }
        Ok(())
    }
}

fn to_timestamp(span: TimeSpan) -> Timestamp {
    Timestamp::from_ticks(u64::try_from(span.Duration).unwrap_or(0))
}

fn after(last: Option<Timestamp>, time: Timestamp) -> Timestamp {
    last.map_or(time, |last| time.max(last.saturating_add(MIN_STEP)))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Sender, TryRecvError, channel};

    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;

    use super::super::device::warp_device;
    use super::*;

    struct ChannelSink(Sender<String>);

    impl CaptureSink<GpuFrame> for ChannelSink {
        fn on_event(&mut self, event: CaptureEvent<GpuFrame>) {
            let _ = self.0.send(format!("{event:?}"));
        }
    }

    fn frames() -> (Frames, std::sync::mpsc::Receiver<String>) {
        let device = warp_device();
        let dxgi: IDXGIDevice = device.cast().unwrap();
        let winrt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .unwrap()
            .cast()
            .unwrap();
        let (sender, receiver) = channel();
        let size = SizeInt32 {
            Width: 64,
            Height: 64,
        };
        (
            Frames::new(Box::new(ChannelSink(sender)), device, winrt, size, Some(60)).unwrap(),
            receiver,
        )
    }

    #[test]
    fn only_the_first_terminal_event_is_reported() {
        let (frames, receiver) = frames();
        frames.lost("first".to_owned());
        frames.closed();
        frames.lost("second".to_owned());
        assert!(!frames.is_running());
        assert_eq!(
            receiver.try_iter().collect::<Vec<_>>(),
            [r#"Lost("first")"#]
        );
    }

    #[test]
    fn stop_drops_the_sink_and_silences_events() {
        let (frames, receiver) = frames();
        frames.stop();
        frames.closed();
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn time_spans_become_qpc_ticks() {
        assert_eq!(to_timestamp(TimeSpan { Duration: 12_345 }).ticks(), 12_345);
        assert_eq!(to_timestamp(TimeSpan { Duration: -1 }).ticks(), 0);
    }

    #[test]
    fn frames_with_the_same_time_stay_in_order() {
        let times = [100_000, 100_000, 100_000, 157_000, 156_000, 400_000];
        let mut last = None;
        let given = times.map(|ticks| {
            let time = after(last, Timestamp::from_ticks(ticks));
            last = Some(time);
            time.ticks()
        });
        assert_eq!(
            given,
            [100_000, 110_000, 120_000, 157_000, 167_000, 400_000]
        );
    }
}
