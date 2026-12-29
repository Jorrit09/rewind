use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;

use super::PictureError;
use crate::codec::receive_packets;
use crate::packet;

/// JPEG quality on FFmpeg's scale, where 2 is best and 31 worst.
const QUALITY: i32 = 5;

pub(super) fn jpeg(frame: &AVFrame) -> Result<Vec<u8>, PictureError> {
    let mut encoder = encoder(ffi::AV_CODEC_ID_MJPEG, frame)?;
    encoder.set_flags(encoder.flags | ffi::AV_CODEC_FLAG_QSCALE as i32);
    let lambda = QUALITY * ffi::FF_QP2LAMBDA as i32;
    unsafe {
        let raw = encoder.as_mut_ptr();
        (*raw).global_quality = lambda;
        (*raw).color_range = ffi::AVCOL_RANGE_JPEG;
    }
    let mut picture = frame.clone();
    unsafe { (*picture.as_mut_ptr()).quality = lambda };
    encode(encoder, picture)
}

pub(crate) fn png(frame: &AVFrame) -> Result<Vec<u8>, PictureError> {
    encode(encoder(ffi::AV_CODEC_ID_PNG, frame)?, frame.clone())
}

fn encoder(id: ffi::AVCodecID, frame: &AVFrame) -> Result<AVCodecContext, PictureError> {
    let codec = AVCodec::find_encoder(id).ok_or(PictureError::Missing("encoder"))?;
    let mut encoder = AVCodecContext::new(&codec);
    encoder.set_width(frame.width);
    encoder.set_height(frame.height);
    encoder.set_pix_fmt(frame.format);
    encoder.set_time_base(ffi::AVRational { num: 1, den: 1 });
    Ok(encoder)
}

fn encode(mut encoder: AVCodecContext, mut picture: AVFrame) -> Result<Vec<u8>, PictureError> {
    encoder.open(None)?;
    picture.set_pts(0);
    encoder.send_frame(Some(&picture))?;
    encoder.send_frame(None)?;
    let mut data = Vec::new();
    receive_packets::<PictureError>(&mut encoder, |packet, _| {
        data.extend_from_slice(packet::bytes(&packet));
        Ok(())
    })?;
    if data.is_empty() {
        return Err(PictureError::Missing("picture output"));
    }
    Ok(data)
}
