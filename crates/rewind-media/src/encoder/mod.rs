mod backend;
pub(crate) mod d3d11;
mod ffmpeg;
mod rate;

use std::sync::Arc;
use std::time::Duration;

use rewind_core::buffer::VideoPacket;
use rewind_core::platform::{GpuSurface, GpuVendor};
use rewind_core::time::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Av1,
    Hevc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFormat {
    pub codec: VideoCodec,
    pub encoder: &'static str,
    pub width: u32,
    pub height: u32,
    pub ten_bit: bool,
    pub extradata: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderSettings {
    pub fps: u32,
    pub keyframe_interval: Duration,
    /// How much of the recording stays in memory.
    pub window: Duration,
}

impl Default for EncoderSettings {
    fn default() -> Self {
        Self {
            fps: 60,
            keyframe_interval: Duration::from_secs(1),
            window: Duration::from_secs(45),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    #[error("no hardware encoder for {0:?}")]
    Unsupported(GpuVendor),
    #[error("frame is {got:?}, encoder expects {expected:?}")]
    SizeChanged {
        expected: (u32, u32),
        got: (u32, u32),
    },
    #[error("timestamp out of range")]
    Timestamp,
    #[error(transparent)]
    Ffmpeg(#[from] rsmpeg::error::RsmpegError),
}

/// Encodes GPU frames into packets. All frames must come from the device of the first frame,
/// and the encoder cannot be used again after `finish`.
pub trait VideoEncoder: Send {
    fn format(&self) -> &Arc<VideoFormat>;
    fn encode(
        &mut self,
        frame: Box<dyn GpuSurface>,
        time: Timestamp,
        out: &mut Vec<VideoPacket>,
    ) -> Result<(), EncodeError>;
    fn finish(&mut self, out: &mut Vec<VideoPacket>) -> Result<(), EncodeError>;
}

pub fn open_encoder(
    vendor: GpuVendor,
    first: &dyn GpuSurface,
    settings: EncoderSettings,
) -> Result<Box<dyn VideoEncoder>, EncodeError> {
    ffmpeg::FfmpegEncoder::open(vendor, first, settings)
        .map(|encoder| Box::new(encoder) as Box<dyn VideoEncoder>)
}
