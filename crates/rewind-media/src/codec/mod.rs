//! What recording, playing, shrinking and trimming all need from FFmpeg.

mod decode;
pub(crate) mod encoder;
pub(crate) mod gpu;
mod open;
mod output;

use std::ffi::CString;
use std::path::Path;

use rsmpeg::avcodec::{AVCodecContext, AVPacket};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

pub(crate) use decode::{Converter, DecodeOn, decoder};
pub(crate) use open::open_with;
pub(crate) use output::Output;

/// None when the path is not valid UTF-8 or contains a NUL.
pub(crate) fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.to_str()?).ok()
}

pub(crate) fn missing_encoder() -> RsmpegError {
    RsmpegError::AVError(ffi::AVERROR_ENCODER_NOT_FOUND)
}

/// Gives every packet that the encoder has ready to `each`.
pub(crate) fn receive_packets<E: From<RsmpegError>>(
    encoder: &mut AVCodecContext,
    mut each: impl FnMut(AVPacket, &AVCodecContext) -> Result<(), E>,
) -> Result<(), E> {
    loop {
        match encoder.receive_packet() {
            Ok(packet) => each(packet, encoder)?,
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
}
