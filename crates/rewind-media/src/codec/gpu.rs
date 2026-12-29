use std::ffi::CStr;
use std::sync::OnceLock;

use rsmpeg::avcodec::AVCodecContext;
use rsmpeg::avutil::{AVHWDeviceContext, AVHWFramesContext};
use rsmpeg::ffi;

/// NVDEC decodes into this many surfaces: the 16 reference frames H.264 can keep, plus room for the new one.
const DECODE_SURFACES: i32 = 18;

/// Whether the NVIDIA driver can open a CUDA device.
pub(crate) fn cuda_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        AVHWDeviceContext::create(ffi::AV_HWDEVICE_TYPE_CUDA, None, None, 0).is_ok()
    })
}

/// Frames that stay in graphics memory from the decoder to NVENC, with the name of a decoder that fills them.
pub(crate) fn frames(
    codecpar: &ffi::AVCodecParameters,
) -> Option<(&'static CStr, AVHWFramesContext)> {
    let decoder = hardware_decoder(
        codecpar.codec_id,
        ffi::AV_PIX_FMT_CUDA,
        ffi::AV_CODEC_HW_CONFIG_METHOD_HW_FRAMES_CTX,
    )?;
    let device = AVHWDeviceContext::create(ffi::AV_HWDEVICE_TYPE_CUDA, None, None, 0).ok()?;
    let mut frames = device.hwframe_ctx_alloc();
    let data = frames.data();
    data.format = ffi::AV_PIX_FMT_CUDA;
    data.sw_format = if ten_bit(codecpar.format) {
        ffi::AV_PIX_FMT_P010LE
    } else {
        ffi::AV_PIX_FMT_NV12
    };
    data.initial_pool_size = DECODE_SURFACES;
    data.width = codecpar.width;
    data.height = codecpar.height;
    frames.init().ok()?;
    Some((decoder, frames))
}

/// Makes `decoder` decode into `frames`, which must outlive it. FFmpeg only takes a
/// frames context for decoding from `get_format`, so it travels there through `opaque`.
pub(crate) fn decode_into(decoder: &mut AVCodecContext, frames: &AVHWFramesContext) {
    unsafe {
        let raw = decoder.as_mut_ptr();
        (*raw).opaque = frames.as_ptr().cast_mut().cast();
        (*raw).get_format = Some(prefer_cuda);
    }
}

unsafe extern "C" fn prefer_cuda(
    decoder: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let mut cursor = formats;
    unsafe {
        while *cursor != ffi::AV_PIX_FMT_NONE {
            if *cursor == ffi::AV_PIX_FMT_CUDA {
                ffi::av_buffer_unref(&mut (*decoder).hw_frames_ctx);
                (*decoder).hw_frames_ctx = ffi::av_buffer_ref((*decoder).opaque.cast());
                if !(*decoder).hw_frames_ctx.is_null() {
                    return ffi::AV_PIX_FMT_CUDA;
                }
            }
            cursor = cursor.add(1);
        }
        *formats
    }
}

/// A decoder for `id` that can decode into `pixel_format` frames set up through `method`.
pub(crate) fn hardware_decoder(
    id: ffi::AVCodecID,
    pixel_format: ffi::AVPixelFormat,
    method: i32,
) -> Option<&'static CStr> {
    let mut opaque = std::ptr::null_mut();
    loop {
        let codec = unsafe { ffi::av_codec_iterate(&mut opaque).as_ref() }?;
        if codec.id == id
            && unsafe { ffi::av_codec_is_decoder(codec) } != 0
            && decodes_into(codec, pixel_format, method)
        {
            return Some(unsafe { CStr::from_ptr(codec.name) });
        }
    }
}

fn decodes_into(codec: &ffi::AVCodec, pixel_format: ffi::AVPixelFormat, method: i32) -> bool {
    (0..)
        .map_while(|index| unsafe { ffi::avcodec_get_hw_config(codec, index).as_ref() })
        .any(|config| config.pix_fmt == pixel_format && config.methods & method != 0)
}

fn ten_bit(format: i32) -> bool {
    unsafe { ffi::av_pix_fmt_desc_get(format).as_ref() }
        .is_some_and(|description| description.comp[0].depth > 8)
}
