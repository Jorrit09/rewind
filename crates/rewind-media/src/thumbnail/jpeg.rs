use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avutil::AVFrame;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::ThumbnailError;

/// JPEG quality on FFmpeg's scale, where 2 is best and 31 worst.
const QUALITY: i32 = 5;

pub(super) fn encode(frame: &AVFrame) -> Result<Vec<u8>, ThumbnailError> {
    let codec =
        AVCodec::find_encoder(ffi::AV_CODEC_ID_MJPEG).ok_or(ThumbnailError::Missing("encoder"))?;
    let mut encoder = AVCodecContext::new(&codec);
    encoder.set_width(frame.width);
    encoder.set_height(frame.height);
    encoder.set_pix_fmt(frame.format);
    encoder.set_time_base(ffi::AVRational { num: 1, den: 1 });
    encoder.set_flags(encoder.flags | ffi::AV_CODEC_FLAG_QSCALE as i32);
    let lambda = QUALITY * ffi::FF_QP2LAMBDA as i32;
    unsafe {
        let raw = encoder.as_mut_ptr();
        (*raw).global_quality = lambda;
        (*raw).color_range = ffi::AVCOL_RANGE_JPEG;
    }
    encoder.open(None)?;

    let mut picture = frame.clone();
    unsafe { (*picture.as_mut_ptr()).quality = lambda };
    picture.set_pts(0);
    encoder.send_frame(Some(&picture))?;
    encoder.send_frame(None)?;
    let mut data = Vec::new();
    loop {
        match encoder.receive_packet() {
            Ok(packet) => data.extend_from_slice(packet_data(&packet)),
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => break,
            Err(error) => return Err(error.into()),
        }
    }
    if data.is_empty() {
        return Err(ThumbnailError::Missing("JPEG output"));
    }
    Ok(data)
}

fn packet_data(packet: &rsmpeg::avcodec::AVPacket) -> &[u8] {
    let size = usize::try_from(packet.size).unwrap_or(0);
    if packet.data.is_null() || size == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(packet.data, size) }
}
