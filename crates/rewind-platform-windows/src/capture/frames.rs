use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rewind_core::platform::{CaptureEvent, CaptureSink};
use rewind_core::time::Timestamp;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::Direct3D11CaptureFramePool;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::core::{Interface, Result};

use super::texture::{GpuFrame, TexturePool};

pub(super) const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
pub(super) const BUFFERS: i32 = 2;

/// Windows sometimes gives two frames the same time. The clip's 1/90000 s clock must still tell them apart.
const MIN_STEP: Duration = Duration::from_millis(1);

struct AgileDevice(IDirect3DDevice);

// Devices made by CreateDirect3D11DeviceFromDXGIDevice are agile.
unsafe impl Send for AgileDevice {}

struct State {
    sink: Option<Box<dyn CaptureSink<GpuFrame>>>,
    device: ID3D11Device,
    winrt_device: AgileDevice,
    pool: TexturePool,
    size: SizeInt32,
    last_time: Option<Timestamp>,
    dropped: u64,
    running: bool,
}

pub(super) struct Frames(Mutex<State>);

impl Frames {
    pub fn new(
        sink: Box<dyn CaptureSink<GpuFrame>>,
        device: ID3D11Device,
        winrt_device: IDirect3DDevice,
        size: SizeInt32,
    ) -> Result<Self> {
        let pool = TexturePool::new(device.clone(), unsafe { device.GetImmediateContext()? });
        Ok(Self(Mutex::new(State {
            sink: Some(sink),
            device,
            winrt_device: AgileDevice(winrt_device),
            pool,
            size,
            last_time: None,
            dropped: 0,
            running: true,
        })))
    }

    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    pub fn stop(&self) {
        let sink = {
            let mut state = self.lock();
            state.running = false;
            state.sink.take()
        };
        drop(sink);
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
            state.running = false;
            state.emit(CaptureEvent::Lost(e.to_string()));
        }
    }

    fn finish(&self, event: CaptureEvent<GpuFrame>) {
        let mut state = self.lock();
        if state.running {
            state.running = false;
            state.emit(event);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn emit(&mut self, event: CaptureEvent<GpuFrame>) {
        if let Some(sink) = &mut self.sink {
            sink.on_event(event);
        }
    }

    fn next_frame(&mut self, pool: &Direct3D11CaptureFramePool) -> Result<()> {
        let Ok(frame) = pool.TryGetNextFrame() else {
            return Ok(());
        };
        let size = frame.ContentSize()?;
        if size != self.size {
            self.size = size;
            pool.Recreate(&self.winrt_device.0, PIXEL_FORMAT, BUFFERS, size)?;
            let (width, height) = (size.Width.max(0) as u32, size.Height.max(0) as u32);
            self.emit(CaptureEvent::Resized { width, height });
            return frame.Close();
        }

        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let timestamp = to_timestamp(frame.SystemRelativeTime()?);

        let copied = self.pool.copy(&texture, &desc)?;
        frame.Close()?;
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
            Frames::new(Box::new(ChannelSink(sender)), device, winrt, size).unwrap(),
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
