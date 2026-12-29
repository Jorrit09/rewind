use std::ffi::CStr;

use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVCodecParameters};
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext, AVHWFramesContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::{gpu, open_with};

pub(crate) enum DecodeOn<'a> {
    /// On this many threads, or `auto`.
    Processor(&'static CStr),
    /// On the graphics card, with room for this many frames that the caller keeps.
    Device(&'a AVHWDeviceContext, i32),
    /// On an NVIDIA card into frames that must outlive the decoder.
    Frames(&'a (&'static CStr, AVHWFramesContext)),
}

pub(crate) fn decoder(
    codecpar: &AVCodecParameters,
    time_base: ffi::AVRational,
    on: DecodeOn<'_>,
) -> Result<AVCodecContext, RsmpegError> {
    let codec = match on {
        DecodeOn::Processor(_) => AVCodec::find_decoder(codecpar.codec_id),
        DecodeOn::Device(..) => gpu::hardware_decoder(
            codecpar.codec_id,
            ffi::AV_PIX_FMT_D3D11,
            ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX,
        )
        .and_then(AVCodec::find_decoder_by_name),
        DecodeOn::Frames((name, _)) => AVCodec::find_decoder_by_name(name),
    }
    .ok_or(RsmpegError::AVError(ffi::AVERROR_DECODER_NOT_FOUND))?;
    let mut decoder = AVCodecContext::new(&codec);
    decoder.apply_codecpar(codecpar)?;
    decoder.set_pkt_timebase(time_base);
    let mut threads = c"1";
    match on {
        DecodeOn::Processor(wanted) => threads = wanted,
        DecodeOn::Device(device, kept) => {
            decoder.set_hw_device_ctx(device.clone());
            unsafe { (*decoder.as_mut_ptr()).extra_hw_frames = kept };
        }
        DecodeOn::Frames((_, frames)) => gpu::decode_into(&mut decoder, frames),
    }
    open_with(&mut decoder, &[(c"threads", threads)])?;
    Ok(decoder)
}

/// Turns frames into the pixel format an encoder wants.
pub(crate) struct Converter {
    pixel_format: ffi::AVPixelFormat,
    scaler: Option<(i32, SwsContext)>,
}

impl Converter {
    pub fn new(pixel_format: ffi::AVPixelFormat) -> Self {
        Self {
            pixel_format,
            scaler: None,
        }
    }

    pub fn convert(&mut self, frame: AVFrame) -> Result<AVFrame, RsmpegError> {
        if frame.format == self.pixel_format {
            return Ok(frame);
        }
        let source = frame.format;
        if self
            .scaler
            .as_ref()
            .is_none_or(|(format, _)| *format != source)
        {
            let context = SwsContext::get_context(
                frame.width,
                frame.height,
                source,
                frame.width,
                frame.height,
                self.pixel_format,
                ffi::SWS_BICUBIC,
                None,
                None,
                None,
            )
            .ok_or_else(unknown_format)?;
            self.scaler = Some((source, context));
        }
        let Some((_, scaler)) = self.scaler.as_mut() else {
            return Err(unknown_format());
        };
        let mut converted = AVFrame::new();
        converted.set_format(self.pixel_format);
        converted.set_width(frame.width);
        converted.set_height(frame.height);
        converted.alloc_buffer()?;
        scaler.scale_frame(&frame, 0, frame.height, &mut converted)?;
        converted.set_pts(frame.pts);
        Ok(converted)
    }
}

fn unknown_format() -> RsmpegError {
    RsmpegError::AVError(ffi::AVERROR(ffi::ENOSYS))
}
