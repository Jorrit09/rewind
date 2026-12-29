use std::ptr;

use rsmpeg::avcodec::{AVCodecParameters, AVPacket};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

pub(crate) fn with_bytes(data: &[u8]) -> Result<AVPacket, RsmpegError> {
    let mut packet = AVPacket::new();
    let size = i32::try_from(data.len()).map_err(RsmpegError::TryFromIntError)?;
    unsafe {
        let raw = packet.as_mut_ptr();
        if ffi::av_new_packet(raw, size) < 0 {
            return Err(no_memory());
        }
        ptr::copy_nonoverlapping(data.as_ptr(), (*raw).data, data.len());
    }
    Ok(packet)
}

pub(crate) fn bytes(packet: &AVPacket) -> &[u8] {
    unsafe { slice(packet.data, packet.size) }
}

/// The same packet with `header` in front of its bytes.
pub(crate) fn prefixed(packet: &AVPacket, header: &[u8]) -> Result<AVPacket, RsmpegError> {
    let mut whole = with_bytes(&[header, bytes(packet)].concat())?;
    whole.set_pts(packet.pts);
    whole.set_dts(packet.dts);
    whole.set_duration(packet.duration);
    whole.set_flags(packet.flags);
    Ok(whole)
}

/// How a video has to be turned before it is shown, as phones store it.
pub(crate) fn display_matrix(codecpar: &ffi::AVCodecParameters) -> Option<&[u8]> {
    let data = unsafe {
        ffi::av_packet_side_data_get(
            codecpar.coded_side_data,
            codecpar.nb_coded_side_data,
            ffi::AV_PKT_DATA_DISPLAYMATRIX,
        )
        .as_ref()
    }?;
    (data.size >= 9 * size_of::<i32>())
        .then(|| unsafe { std::slice::from_raw_parts(data.data, data.size) })
}

pub(crate) fn copy_display_matrix(
    from: &ffi::AVCodecParameters,
    to: &mut AVCodecParameters,
) -> Result<(), RsmpegError> {
    let Some(matrix) = display_matrix(from) else {
        return Ok(());
    };
    unsafe {
        let to = &mut *to.as_mut_ptr();
        let new = ffi::av_packet_side_data_new(
            &mut to.coded_side_data,
            &mut to.nb_coded_side_data,
            ffi::AV_PKT_DATA_DISPLAYMATRIX,
            matrix.len(),
            0,
        );
        let new = new.as_ref().ok_or_else(no_memory)?;
        ptr::copy_nonoverlapping(matrix.as_ptr(), new.data, matrix.len());
    }
    Ok(())
}

pub(crate) fn extradata(codecpar: &ffi::AVCodecParameters) -> &[u8] {
    unsafe { slice(codecpar.extradata, codecpar.extradata_size) }
}

pub(crate) fn set_extradata(
    codecpar: &mut ffi::AVCodecParameters,
    data: &[u8],
) -> Result<(), RsmpegError> {
    let size = i32::try_from(data.len()).map_err(RsmpegError::TryFromIntError)?;
    let padded = data.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
    let copy = unsafe { ffi::av_mallocz(padded) }.cast::<u8>();
    if copy.is_null() {
        return Err(no_memory());
    }
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr(), copy, data.len());
        ffi::av_freep((&raw mut codecpar.extradata).cast());
    }
    codecpar.extradata = copy;
    codecpar.extradata_size = size;
    Ok(())
}

pub(crate) unsafe fn slice<'a>(data: *const u8, size: i32) -> &'a [u8] {
    match usize::try_from(size) {
        Ok(size) if size > 0 && !data.is_null() => unsafe {
            std::slice::from_raw_parts(data, size)
        },
        _ => &[],
    }
}

fn no_memory() -> RsmpegError {
    RsmpegError::AVError(ffi::AVERROR(ffi::ENOMEM))
}
