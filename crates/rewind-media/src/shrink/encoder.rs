use std::ffi::CStr;

use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::avutil::AVHWFramesContext;
use rsmpeg::ffi;

use super::{ShrinkError, gpu};
use crate::open::open_with;

const MAX_FPS: i32 = 240;
const FALLBACK_FPS: f64 = 60.0;

/// An encoder with the settings to use it with. The ones with `cuda` run on an NVIDIA card.
pub(crate) struct Choice {
    pub name: &'static CStr,
    pub cuda: bool,
    pub pixel_format: ffi::AVPixelFormat,
    pub options: &'static [(&'static CStr, &'static CStr)],
}

/// AV1 on the graphics card where it can, which keeps the processor free, otherwise SVT-AV1 on
/// the processor. Both lose little on game footage.
/// Without `maxrate`, NVENC caps the bitrate at the lowest AV1 level that fits the picture and `cq` does nothing.
pub(crate) const SMALL: &[Choice] = &[
    Choice {
        name: c"av1_nvenc",
        cuda: true,
        pixel_format: ffi::AV_PIX_FMT_P010LE,
        options: &[
            (c"preset", c"p3"),
            (c"tune", c"hq"),
            (c"rc", c"vbr"),
            (c"cq", c"35"),
            (c"maxrate", c"300M"),
            (c"rc-lookahead", c"32"),
            (c"lookahead_level", c"1"),
            (c"highbitdepth", c"1"),
        ],
    },
    Choice {
        name: c"libsvtav1",
        cuda: false,
        pixel_format: ffi::AV_PIX_FMT_YUV420P10LE,
        options: &[(c"crf", c"38"), (c"preset", c"8")],
    },
];

/// What the encoder needs to know about the video it gets.
pub(crate) struct Picture {
    pub width: i32,
    pub height: i32,
    pub time_base: ffi::AVRational,
    pub fps: Option<f64>,
    pub sample_aspect_ratio: ffi::AVRational,
    pub colors: Colors,
}

impl Picture {
    pub fn of(
        codecpar: &ffi::AVCodecParameters,
        time_base: ffi::AVRational,
        fps: Option<f64>,
    ) -> Self {
        Self {
            width: codecpar.width,
            height: codecpar.height,
            time_base,
            fps,
            sample_aspect_ratio: codecpar.sample_aspect_ratio,
            colors: Colors {
                range: codecpar.color_range,
                primaries: codecpar.color_primaries,
                transfer: codecpar.color_trc,
                space: codecpar.color_space,
                chroma_location: codecpar.chroma_location,
            },
        }
    }
}

pub(crate) fn average_fps(stream: &AVStreamRef) -> Option<f64> {
    let average = stream.avg_frame_rate;
    (average.num > 0 && average.den > 0).then(|| f64::from(average.num) / f64::from(average.den))
}

#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub range: ffi::AVColorRange,
    pub primaries: ffi::AVColorPrimaries,
    pub transfer: ffi::AVColorTransferCharacteristic,
    pub space: ffi::AVColorSpace,
    pub chroma_location: ffi::AVChromaLocation,
}

/// Opens the first encoder that works, with the pixel format it wants its frames in.
/// Frames already in graphics memory only go to NVENC, which needs CUDA.
pub(crate) fn open(
    picture: &Picture,
    gpu: Option<&AVHWFramesContext>,
    choices: &[Choice],
) -> Result<(AVCodecContext, ffi::AVPixelFormat), ShrinkError> {
    let mut last_error = ShrinkError::MissingCodec("encoder for this video");
    for choice in choices {
        if choice.cuda != gpu.is_some() && !(choice.cuda && gpu::cuda_available()) {
            continue;
        }
        let Some(codec) = AVCodec::find_encoder_by_name(choice.name) else {
            continue;
        };
        match open_one(&codec, choice, picture, gpu) {
            Ok(encoder) => {
                tracing::info!(encoder = ?choice.name, on_gpu = gpu.is_some(), "encoding with");
                return Ok(encoder);
            }
            Err(error) => {
                tracing::info!(encoder = ?choice.name, "encoder not available: {error}");
                last_error = error;
            }
        }
    }
    Err(last_error)
}

fn open_one(
    codec: &AVCodec,
    choice: &Choice,
    picture: &Picture,
    gpu: Option<&AVHWFramesContext>,
) -> Result<(AVCodecContext, ffi::AVPixelFormat), ShrinkError> {
    let mut encoder = AVCodecContext::new(codec);
    encoder.set_width(picture.width);
    encoder.set_height(picture.height);
    let pixel_format = match gpu {
        Some(frames) => {
            encoder.set_hw_frames_ctx(frames.clone());
            ffi::AV_PIX_FMT_CUDA
        }
        None => choice.pixel_format,
    };
    encoder.set_pix_fmt(pixel_format);
    encoder.set_time_base(picture.time_base);
    encoder.set_sample_aspect_ratio(picture.sample_aspect_ratio);
    encoder.set_framerate(frame_rate(picture.fps));
    encoder.set_bit_rate(0);
    encoder.set_flags(encoder.flags | ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
    unsafe {
        let raw = encoder.as_mut_ptr();
        (*raw).color_range = picture.colors.range;
        (*raw).color_primaries = picture.colors.primaries;
        (*raw).color_trc = picture.colors.transfer;
        (*raw).colorspace = picture.colors.space;
        (*raw).chroma_sample_location = picture.colors.chroma_location;
    }
    open_with(&mut encoder, choice.options)?;
    Ok((encoder, pixel_format))
}

/// A whole frame rate for rate control. Encoders refuse more than 240 and the timestamps keep the real timing.
fn frame_rate(fps: Option<f64>) -> ffi::AVRational {
    let fps = fps
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .unwrap_or(FALLBACK_FPS);
    ffi::AVRational {
        num: (fps.round() as i32).clamp(1, MAX_FPS),
        den: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_rate_stays_within_what_encoders_accept() {
        assert_eq!(frame_rate(Some(140.5)).num, 141);
        assert_eq!(frame_rate(Some(10_000_000.0)).num, MAX_FPS);
        assert_eq!(frame_rate(None).num, 60);
        assert_eq!(frame_rate(Some(f64::NAN)).num, 60);
        assert_eq!(frame_rate(Some(0.1)).num, 1);
        assert_eq!(frame_rate(Some(60.0)).den, 1);
    }
}
