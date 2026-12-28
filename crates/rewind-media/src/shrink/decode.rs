use std::ffi::CStr;

use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVCodecParameters};
use rsmpeg::avutil::{AVFrame, AVHWFramesContext};
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::{ShrinkError, gpu};

/// Opens a decoder that leaves its frames in graphics memory when it gets frames for that.
pub(crate) fn open(
    codecpar: &AVCodecParameters,
    time_base: ffi::AVRational,
    gpu: Option<&(&'static CStr, AVHWFramesContext)>,
) -> Result<AVCodecContext, ShrinkError> {
    let codec = match gpu {
        Some((name, _)) => AVCodec::find_decoder_by_name(name),
        None => AVCodec::find_decoder(codecpar.codec_id),
    }
    .ok_or(ShrinkError::MissingCodec("video"))?;
    let mut decoder = AVCodecContext::new(&codec);
    decoder.apply_codecpar(codecpar)?;
    if let Some((_, frames)) = gpu {
        gpu::decode_into(&mut decoder, frames);
    }
    decoder.set_pkt_timebase(time_base);
    decoder.open(None)?;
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

    pub fn convert(&mut self, frame: AVFrame) -> Result<AVFrame, ShrinkError> {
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
            .ok_or(ShrinkError::MissingCodec("pixel format conversion"))?;
            self.scaler = Some((source, context));
        }
        let Some((_, scaler)) = self.scaler.as_mut() else {
            return Err(ShrinkError::MissingCodec("pixel format conversion"));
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
