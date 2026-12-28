use std::path::Path;

use rewind_core::platform::{ColorMatrix, GpuPicture};
use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext, AVHWFramesContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::{PlayerError, source};
use crate::open::open_with;
use crate::shrink::gpu;

/// Pictures that wait to be shown, on top of what the decoder itself needs.
const EXTRA_SURFACES: i32 = 6;
const HD_HEIGHT: i32 = 720;

/// A decoded picture and when it is shown, in seconds from the start of the clip.
pub struct VideoFrame {
    frame: AVFrame,
    pub time: f64,
}

// The frame only refers to reference-counted graphics memory of a multithread-protected device.
unsafe impl Send for VideoFrame {}

impl VideoFrame {
    pub fn picture(&self) -> GpuPicture {
        let frame = &self.frame;
        GpuPicture {
            texture: frame.data[0].cast(),
            slice: u32::try_from(frame.data[1] as usize).unwrap_or(0),
            width: u32::try_from(frame.width).unwrap_or(0),
            height: u32::try_from(frame.height).unwrap_or(0),
            matrix: match frame.colorspace {
                ffi::AVCOL_SPC_BT709 => ColorMatrix::Bt709,
                ffi::AVCOL_SPC_BT2020_NCL | ffi::AVCOL_SPC_BT2020_CL => ColorMatrix::Bt2020,
                ffi::AVCOL_SPC_UNSPECIFIED if frame.height >= HD_HEIGHT => ColorMatrix::Bt709,
                _ => ColorMatrix::Bt601,
            },
            full_range: frame.color_range == ffi::AVCOL_RANGE_JPEG,
        }
    }
}

pub(super) struct VideoReader {
    input: AVFormatContextInput,
    index: usize,
    decoder: AVCodecContext,
    base: ffi::AVRational,
    start: f64,
    upload: Upload,
    ended: bool,
}

impl VideoReader {
    /// Opens the video of a clip with its first picture. Decodes on the graphics card when it can.
    pub fn open(
        path: &Path,
        device: &AVHWDeviceContext,
    ) -> Result<(Self, VideoFrame), PlayerError> {
        Self::try_open(path, device, true).or_else(|error| {
            if matches!(error, PlayerError::Io(_)) {
                return Err(error);
            }
            tracing::debug!("not decoding on the graphics card: {error}");
            Self::try_open(path, device, false)
        })
    }

    pub fn try_open(
        path: &Path,
        device: &AVHWDeviceContext,
        on_gpu: bool,
    ) -> Result<(Self, VideoFrame), PlayerError> {
        let mut input = source::open(path)?;
        let index = input
            .streams()
            .iter()
            .position(is_video)
            .ok_or(PlayerError::NoVideo)?;
        source::keep_streams(&mut input, |stream| stream == index);
        let (decoder, base) = decoder(&input, index, on_gpu.then_some(device))?;
        let mut reader = Self {
            start: source::start(&input),
            input,
            index,
            decoder,
            base,
            upload: Upload::new(device.clone()),
            ended: false,
        };
        let first = reader.next()?.ok_or(PlayerError::NoVideo)?;
        Ok((reader, first))
    }

    pub fn duration(&self) -> f64 {
        source::duration(&self.input)
    }

    /// Width divided by height as it should be shown.
    pub fn aspect(&self) -> f32 {
        let stream = &self.input.streams()[self.index];
        let codecpar = stream.codecpar();
        let ratio = codecpar.sample_aspect_ratio;
        let pixel = if ratio.num > 0 && ratio.den > 0 {
            ratio.num as f32 / ratio.den as f32
        } else {
            1.0
        };
        codecpar.width.max(1) as f32 * pixel / codecpar.height.max(1) as f32
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn seek(&mut self, at: f64) -> Result<(), PlayerError> {
        source::seek(&mut self.input, at)?;
        self.decoder.flush_buffers();
        self.ended = false;
        Ok(())
    }

    /// The next picture, or `None` at the end. Damaged parts are skipped.
    pub fn next(&mut self) -> Result<Option<VideoFrame>, PlayerError> {
        loop {
            match self.decoder.receive_frame() {
                Ok(frame) => {
                    let time = source::seconds(frame.best_effort_timestamp, self.base) - self.start;
                    let frame = self.upload.upload(frame)?;
                    return Ok(Some(VideoFrame { frame, time }));
                }
                Err(RsmpegError::DecoderDrainError) => {}
                Err(RsmpegError::DecoderFlushedError) => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
            let packet = loop {
                match self.input.read_packet()? {
                    Some(packet) if usize::try_from(packet.stream_index) != Ok(self.index) => {}
                    packet => break packet,
                }
            };
            match self.decoder.send_packet(packet.as_ref()) {
                Ok(()) | Err(RsmpegError::DecoderFlushedError) => {}
                Err(error) => tracing::debug!("skipping a damaged part: {error}"),
            }
        }
    }
}

fn is_video(stream: &rsmpeg::avformat::AVStreamRef<'_>) -> bool {
    let cover = ffi::AV_DISPOSITION_ATTACHED_PIC as i32;
    stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO && stream.disposition & cover == 0
}

fn decoder(
    input: &AVFormatContextInput,
    index: usize,
    device: Option<&AVHWDeviceContext>,
) -> Result<(AVCodecContext, ffi::AVRational), PlayerError> {
    let stream = &input.streams()[index];
    let codecpar = stream.codecpar();
    let codec = if device.is_some() {
        gpu::hardware_decoder(
            codecpar.codec_id,
            ffi::AV_PIX_FMT_D3D11,
            ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX,
        )
        .and_then(AVCodec::find_decoder_by_name)
    } else {
        AVCodec::find_decoder(codecpar.codec_id)
    }
    .ok_or(PlayerError::Missing("decoder"))?;
    let mut decoder = AVCodecContext::new(&codec);
    decoder.apply_codecpar(&codecpar)?;
    decoder.set_pkt_timebase(stream.time_base);
    let mut threads = c"auto";
    if let Some(device) = device {
        decoder.set_hw_device_ctx(device.clone());
        unsafe { (*decoder.as_mut_ptr()).extra_hw_frames = EXTRA_SURFACES };
        threads = c"1";
    }
    open_with(&mut decoder, &[(c"threads", threads)])?;
    Ok((decoder, stream.time_base))
}

/// Puts pictures that were decoded on the processor in graphics memory, so all look the same
/// from there on.
struct Upload {
    device: AVHWDeviceContext,
    target: Option<(Shape, SwsContext, AVHWFramesContext)>,
}

type Shape = (i32, i32, i32);

impl Upload {
    fn new(device: AVHWDeviceContext) -> Self {
        Self {
            device,
            target: None,
        }
    }

    fn upload(&mut self, frame: AVFrame) -> Result<AVFrame, PlayerError> {
        if frame.format == ffi::AV_PIX_FMT_D3D11 {
            return Ok(frame);
        }
        let shape = (frame.format, frame.width, frame.height);
        let (width, height) = ((frame.width + 1) & !1, (frame.height + 1) & !1);
        if self.target.as_ref().is_none_or(|(old, ..)| *old != shape) {
            let scaler = SwsContext::get_context(
                frame.width,
                frame.height,
                frame.format,
                width,
                height,
                ffi::AV_PIX_FMT_NV12,
                ffi::SWS_BILINEAR,
                None,
                None,
                None,
            )
            .ok_or(PlayerError::Missing("pixel format conversion"))?;
            let mut frames = self.device.hwframe_ctx_alloc();
            let data = frames.data();
            data.format = ffi::AV_PIX_FMT_D3D11;
            data.sw_format = ffi::AV_PIX_FMT_NV12;
            data.width = width;
            data.height = height;
            data.initial_pool_size = 0;
            frames.init()?;
            self.target = Some((shape, scaler, frames));
        }
        let Some((_, scaler, frames)) = &mut self.target else {
            return Err(PlayerError::Missing("pixel format conversion"));
        };
        let mut converted = AVFrame::new();
        converted.set_format(ffi::AV_PIX_FMT_NV12);
        converted.set_width(width);
        converted.set_height(height);
        converted.alloc_buffer()?;
        scaler.scale_frame(&frame, 0, frame.height, &mut converted)?;
        let mut uploaded = AVFrame::new();
        frames.get_buffer(&mut uploaded)?;
        uploaded.hwframe_transfer_data(&converted)?;
        unsafe {
            let raw = uploaded.as_mut_ptr();
            (*raw).colorspace = frame.colorspace;
            (*raw).color_range = frame.color_range;
        }
        Ok(uploaded)
    }
}
