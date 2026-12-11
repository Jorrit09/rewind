use std::sync::Arc;
use std::time::Duration;

use rewind_core::buffer::VideoPacket;
use rewind_core::platform::{GpuSurface, GpuVendor};
use rewind_core::time::Timestamp;
use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avutil::{AVDictionary, AVHWFramesContext, ra};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::backend::{Backend, backends};
use super::{EncodeError, EncoderSettings, VideoEncoder, VideoFormat, d3d11};

const TICKS_PER_SECOND: i32 = 10_000_000;

pub(super) struct FfmpegEncoder {
    context: AVCodecContext,
    frames: AVHWFramesContext,
    format: Arc<VideoFormat>,
    keyframe_interval: Duration,
    frame_duration: Duration,
    last_keyframe: Option<Timestamp>,
}

impl FfmpegEncoder {
    pub fn open(
        vendor: GpuVendor,
        first: &dyn GpuSurface,
        settings: EncoderSettings,
    ) -> Result<Self, EncodeError> {
        let candidates = backends(vendor);
        if candidates.is_empty() {
            return Err(EncodeError::Unsupported(vendor));
        }
        let frames = d3d11::frames_context(first)?;
        let mut last_error = EncodeError::Unsupported(vendor);
        for backend in candidates {
            match open_backend(backend, &frames, first, settings) {
                Ok(encoder) => return Ok(encoder),
                Err(error) => {
                    tracing::debug!(encoder = ?backend.name, %error, "encoder did not open");
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }

    fn receive(&mut self, out: &mut Vec<VideoPacket>) -> Result<(), EncodeError> {
        loop {
            match self.context.receive_packet() {
                Ok(packet) => out.push(self.convert(&packet)?),
                Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => {
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn convert(&self, packet: &AVPacket) -> Result<VideoPacket, EncodeError> {
        let duration = u64::try_from(packet.duration)
            .ok()
            .filter(|&ticks| ticks > 0)
            .map_or(self.frame_duration, ticks_to_duration);
        Ok(VideoPacket {
            pts: timestamp(packet.pts)?,
            dts: timestamp(packet.dts)?,
            duration,
            keyframe: packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0,
            data: packet_data(packet).into(),
        })
    }
}

impl VideoEncoder for FfmpegEncoder {
    fn format(&self) -> &Arc<VideoFormat> {
        &self.format
    }

    fn encode(
        &mut self,
        frame: Box<dyn GpuSurface>,
        time: Timestamp,
        out: &mut Vec<VideoPacket>,
    ) -> Result<(), EncodeError> {
        let size = (frame.width(), frame.height());
        let expected = (self.format.width, self.format.height);
        if size != expected {
            return Err(EncodeError::SizeChanged {
                expected,
                got: size,
            });
        }
        let mut frame = d3d11::wrap(frame, &self.frames)?;
        frame.set_pts(i64::try_from(time.ticks()).map_err(|_| EncodeError::Timestamp)?);
        let due = self
            .last_keyframe
            .is_none_or(|last| time.duration_since(last) >= self.keyframe_interval);
        if due {
            frame.set_pict_type(ffi::AV_PICTURE_TYPE_I);
            self.last_keyframe = Some(time);
        }
        match self.context.send_frame(Some(&frame)) {
            Err(RsmpegError::SendFrameAgainError) => {
                self.receive(out)?;
                self.context.send_frame(Some(&frame))?;
            }
            result => result?,
        }
        self.receive(out)
    }

    fn finish(&mut self, out: &mut Vec<VideoPacket>) -> Result<(), EncodeError> {
        match self.context.send_frame(None) {
            Ok(()) | Err(RsmpegError::EncoderFlushedError) => {}
            Err(error) => return Err(error.into()),
        }
        self.receive(out)
    }
}

fn open_backend(
    backend: &Backend,
    frames: &AVHWFramesContext,
    first: &dyn GpuSurface,
    settings: EncoderSettings,
) -> Result<FfmpegEncoder, EncodeError> {
    let codec = AVCodec::find_encoder_by_name(backend.name)
        .ok_or(RsmpegError::AVError(ffi::AVERROR_ENCODER_NOT_FOUND))?;
    let fps = i32::try_from(settings.fps.max(1)).map_err(RsmpegError::TryFromIntError)?;
    let keyframe_frames = settings.keyframe_interval.as_secs_f64() * f64::from(fps);

    let mut context = AVCodecContext::new(&codec);
    context.set_width(i32::try_from(first.width()).map_err(RsmpegError::TryFromIntError)?);
    context.set_height(i32::try_from(first.height()).map_err(RsmpegError::TryFromIntError)?);
    context.set_pix_fmt(ffi::AV_PIX_FMT_D3D11);
    context.set_time_base(ra(1, TICKS_PER_SECOND));
    context.set_framerate(ra(fps, 1));
    context.set_gop_size((keyframe_frames.ceil() as i32).saturating_mul(4).max(1));
    context.set_bit_rate(0);
    context.set_flags(ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
    if let Some(b_frames) = backend.b_frames {
        context.set_max_b_frames(b_frames);
    }
    context.set_hw_frames_ctx(frames.clone());

    let options = backend
        .options
        .iter()
        .fold(None::<AVDictionary>, |dict, (key, value)| {
            Some(match dict {
                Some(dict) => dict.set(key, value, 0),
                None => AVDictionary::new(key, value, 0),
            })
        });
    if let Some(unused) = context.open(options)? {
        tracing::warn!(encoder = ?backend.name, unused = ?unused.get_string(b'=', b',').ok(), "unused encoder options");
    }

    let extradata = extradata(&context);
    let format = Arc::new(VideoFormat {
        codec: backend.codec,
        encoder: backend.name.to_str().unwrap_or_default(),
        width: first.width(),
        height: first.height(),
        ten_bit: backend.ten_bit,
        extradata,
    });
    tracing::info!(
        encoder = format.encoder,
        width = format.width,
        height = format.height,
        "encoder opened"
    );
    Ok(FfmpegEncoder {
        context,
        frames: frames.clone(),
        format,
        keyframe_interval: settings.keyframe_interval,
        frame_duration: Duration::from_secs(1) / settings.fps.max(1),
        last_keyframe: None,
    })
}

fn extradata(context: &AVCodecContext) -> Arc<[u8]> {
    let size = usize::try_from(context.extradata_size).unwrap_or_default();
    if context.extradata.is_null() || size == 0 {
        return Arc::from([]);
    }
    unsafe { std::slice::from_raw_parts(context.extradata, size) }.into()
}

fn packet_data(packet: &AVPacket) -> &[u8] {
    let size = usize::try_from(packet.size).unwrap_or_default();
    if packet.data.is_null() || size == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(packet.data, size) }
}

fn timestamp(value: i64) -> Result<Timestamp, EncodeError> {
    u64::try_from(value)
        .map(Timestamp::from_ticks)
        .map_err(|_| EncodeError::Timestamp)
}

fn ticks_to_duration(ticks: u64) -> Duration {
    Duration::from_nanos(ticks.saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_100_ns() {
        assert_eq!(ticks_to_duration(10_000_000), Duration::from_secs(1));
        assert_eq!(timestamp(42).unwrap(), Timestamp::from_ticks(42));
        assert!(matches!(timestamp(-1), Err(EncodeError::Timestamp)));
    }
}
