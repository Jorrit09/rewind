use std::ffi::c_void;
use std::ptr;

use rewind_core::platform::GpuSurface;
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext, AVHWFramesContext};
use rsmpeg::error::{Result, RsmpegError};
use rsmpeg::ffi;

#[repr(C)]
struct D3D11DeviceContext {
    device: *mut c_void,
}

/// Lets FFmpeg use a Direct3D device; takes over the reference to it.
pub(crate) fn device_context(handle: *mut c_void) -> Result<AVHWDeviceContext> {
    if handle.is_null() {
        return Err(RsmpegError::AVError(ffi::AVERROR(ffi::EINVAL)));
    }
    let mut device = AVHWDeviceContext::alloc(ffi::AV_HWDEVICE_TYPE_D3D11VA);
    unsafe {
        let context = device.data as *mut ffi::AVHWDeviceContext;
        let hwctx = (*context).hwctx as *mut D3D11DeviceContext;
        (*hwctx).device = handle;
    }
    device.init()?;
    Ok(device)
}

pub(super) fn frames_context(surface: &dyn GpuSurface) -> Result<AVHWFramesContext> {
    let device = device_context(surface.device_handle())?;

    let mut frames = device.hwframe_ctx_alloc();
    let data = frames.data();
    data.format = ffi::AV_PIX_FMT_D3D11;
    data.sw_format = ffi::AV_PIX_FMT_BGRA;
    data.width = to_int(surface.width())?;
    data.height = to_int(surface.height())?;
    data.initial_pool_size = 0;
    frames.init()?;
    Ok(frames)
}

pub(super) fn wrap(surface: Box<dyn GpuSurface>, frames: &AVHWFramesContext) -> Result<AVFrame> {
    let mut frame = AVFrame::new();
    let width = to_int(surface.width())?;
    let height = to_int(surface.height())?;
    let texture = surface.texture_handle();
    let opaque = Box::into_raw(Box::new(surface)).cast::<c_void>();
    unsafe {
        let raw = frame.as_mut_ptr();
        (*raw).buf[0] = ffi::av_buffer_create(ptr::null_mut(), 0, Some(release), opaque, 0);
        if (*raw).buf[0].is_null() {
            release(opaque, ptr::null_mut());
            return Err(RsmpegError::AVError(ffi::AVERROR(ffi::ENOMEM)));
        }
        (*raw).hw_frames_ctx = ffi::av_buffer_ref(frames.as_ptr());
        if (*raw).hw_frames_ctx.is_null() {
            return Err(RsmpegError::AVError(ffi::AVERROR(ffi::ENOMEM)));
        }
        (*raw).format = ffi::AV_PIX_FMT_D3D11;
        (*raw).width = width;
        (*raw).height = height;
        (*raw).data[0] = texture.cast();
        (*raw).data[1] = ptr::null_mut();
    }
    Ok(frame)
}

unsafe extern "C" fn release(opaque: *mut c_void, _data: *mut u8) {
    drop(unsafe { Box::from_raw(opaque.cast::<Box<dyn GpuSurface>>()) });
}

fn to_int(value: u32) -> Result<i32> {
    i32::try_from(value).map_err(RsmpegError::TryFromIntError)
}
