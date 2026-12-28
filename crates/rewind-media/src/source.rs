use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use rsmpeg::avformat::{
    AVFormatContextInput, AVIOContextContainer, AVIOContextCustom, AVStreamRef,
};
use rsmpeg::avutil::AVMem;
use rsmpeg::ffi;

use crate::player::PlayerError;

const READ_SIZE: usize = 256 * 1024;
const MICROSECONDS: f64 = 1_000_000.0;

/// Opens a clip without getting in the way of renaming or deleting it: FFmpeg's own file access
/// would keep Windows from doing either.
pub(crate) fn open(path: &Path) -> Result<AVFormatContextInput, PlayerError> {
    let mut file = File::open(path)?;
    let mut seeker = file.try_clone()?;
    let size = i64::try_from(file.metadata()?.len()).unwrap_or(i64::MAX);
    let read = Box::new(
        move |_: &mut Vec<u8>, buffer: &mut [u8]| match file.read(buffer) {
            Ok(0) => ffi::AVERROR_EOF,
            Ok(read) => i32::try_from(read).unwrap_or(i32::MAX),
            Err(_) => ffi::AVERROR(ffi::EIO),
        },
    );
    let seek = Box::new(move |_: &mut Vec<u8>, offset: i64, whence: i32| {
        let to = match whence & !(ffi::AVSEEK_FORCE as i32) {
            whence if whence == ffi::AVSEEK_SIZE as i32 => return size,
            0 => SeekFrom::Start(u64::try_from(offset).unwrap_or(0)),
            1 => SeekFrom::Current(offset),
            2 => SeekFrom::End(offset),
            _ => return i64::from(ffi::AVERROR(ffi::EINVAL)),
        };
        seeker
            .seek(to)
            .ok()
            .and_then(|at| i64::try_from(at).ok())
            .unwrap_or_else(|| i64::from(ffi::AVERROR(ffi::EIO)))
    });
    let io = AVIOContextCustom::alloc_context(
        AVMem::new(READ_SIZE),
        false,
        Vec::new(),
        Some(read),
        None,
        Some(seek),
    );
    Ok(AVFormatContextInput::from_io_context(
        AVIOContextContainer::Custom(io),
    )?)
}

/// Reads only the streams for which `wanted` says so.
pub(crate) fn keep_streams(input: &mut AVFormatContextInput, wanted: impl Fn(usize) -> bool) {
    for (index, stream) in input.streams_mut().iter_mut().enumerate() {
        if !wanted(index) {
            unsafe { (*stream.as_mut_ptr()).discard = ffi::AVDISCARD_ALL };
        }
    }
}

/// Whether the stream is the video itself and not a cover picture.
pub(crate) fn is_video(stream: &AVStreamRef<'_>) -> bool {
    let cover = ffi::AV_DISPOSITION_ATTACHED_PIC as i32;
    stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO && stream.disposition & cover == 0
}

pub(crate) fn duration(input: &AVFormatContextInput) -> f64 {
    input.duration.max(0) as f64 / MICROSECONDS
}

/// When the clip starts, which is rarely not zero.
pub(crate) fn start(input: &AVFormatContextInput) -> f64 {
    if input.start_time == ffi::AV_NOPTS_VALUE {
        0.0
    } else {
        input.start_time as f64 / MICROSECONDS
    }
}

/// Goes to the keyframe at or before `at` seconds in the clip.
pub(crate) fn seek(input: &mut AVFormatContextInput, at: f64) -> Result<(), PlayerError> {
    let to = ((at.max(0.0) + start(input)) * MICROSECONDS) as i64;
    Ok(input.seek(-1, to, ffi::AVSEEK_FLAG_BACKWARD as i32)?)
}

pub(crate) fn seconds(timestamp: i64, base: ffi::AVRational) -> f64 {
    timestamp as f64 * f64::from(base.num) / f64::from(base.den.max(1))
}
