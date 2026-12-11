mod aac;

use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::Arc;

use rewind_core::audio::AudioFormat;
use rewind_core::buffer::{Clip, VideoPacket};
use rewind_core::time::Timestamp;
use rsmpeg::avcodec::AVPacket;
use rsmpeg::avformat::AVFormatContextOutput;
use rsmpeg::avutil::{AVDictionary, AVRational};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use crate::audio::fill_gaps;
use crate::encoder::{VideoCodec, VideoFormat};

const TICKS: AVRational = AVRational {
    num: 1,
    den: 10_000_000,
};
const VIDEO_TIME_BASE: AVRational = AVRational {
    num: 1,
    den: 90_000,
};

#[derive(Debug, thiserror::Error)]
pub enum MuxError {
    #[error("the clip has no video")]
    Empty,
    #[error("the path is not valid UTF-8 or contains a NUL")]
    Path,
    #[error("FFmpeg has no AAC encoder")]
    NoAacEncoder,
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

pub fn write_mp4(
    path: &Path,
    clip: &Clip<Arc<VideoFormat>>,
    audio_format: AudioFormat,
) -> Result<(), MuxError> {
    let (Some(start), Some(end)) = (clip.start(), clip.video.iter().map(VideoPacket::end).max())
    else {
        return Err(MuxError::Empty);
    };
    let path = CString::new(path.to_str().ok_or(MuxError::Path)?).map_err(|_| MuxError::Path)?;

    let audio = clip
        .audio
        .iter()
        .map(|packets| aac::encode(&fill_gaps(packets, audio_format, start, end), audio_format))
        .collect::<Result<Vec<_>, _>>()?;

    let mut output = AVFormatContextOutput::builder()
        .format_name(c"mp4")
        .build()?;
    let file = OutputFile::open(&path)?;
    unsafe {
        let context = output.as_mut_ptr();
        (*context).url = ffi::av_strdup(path.as_ptr());
        (*context).pb = file.0;
    }
    let written = write_streams(&mut output, clip, audio, start);
    unsafe { (*output.as_mut_ptr()).pb = std::ptr::null_mut() };
    let closed = file.close();
    written?;
    closed
}

fn write_streams(
    output: &mut AVFormatContextOutput,
    clip: &Clip<Arc<VideoFormat>>,
    audio: Vec<aac::EncodedAudio>,
    start: Timestamp,
) -> Result<(), MuxError> {
    add_video_stream(output, &clip.config)?;
    for track in &audio {
        let mut stream = output.new_stream();
        stream.codecpar_mut().from_context(&track.context);
        stream.set_time_base(track.context.time_base);
    }
    let mut options = Some(AVDictionary::new(c"movflags", c"+faststart", 0));
    output.write_header(&mut options)?;

    let video_base = output.streams()[0].time_base;
    let audio_bases: Vec<_> = (1..=audio.len())
        .map(|i| output.streams()[i].time_base)
        .collect();

    let mut video = clip.video.iter().peekable();
    let mut tracks: Vec<_> = audio
        .into_iter()
        .zip(audio_bases)
        .map(|(track, base)| {
            (
                track.context.time_base,
                base,
                track.packets.into_iter().peekable(),
            )
        })
        .collect();
    loop {
        let next_video = video
            .peek()
            .map(|p| seconds(ticks_since(p.dts, start), TICKS));
        let next_audio = tracks
            .iter_mut()
            .enumerate()
            .filter_map(|(i, (from, _, packets))| {
                packets.peek().map(|p| (i, seconds(p.dts, *from)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match (next_video, next_audio) {
            (Some(v), Some((_, a))) if v <= a => {
                write_video(output, video.next(), start, video_base)?
            }
            (Some(_), None) => write_video(output, video.next(), start, video_base)?,
            (_, Some((index, _))) => {
                let (from, to, packets) = &mut tracks[index];
                if let Some(mut packet) = packets.next() {
                    packet.rescale_ts(*from, *to);
                    packet.set_stream_index(
                        i32::try_from(index + 1).map_err(RsmpegError::TryFromIntError)?,
                    );
                    output.interleaved_write_frame(&mut packet)?;
                }
            }
            (None, None) => break,
        }
    }
    output.write_trailer()?;
    Ok(())
}

struct OutputFile(*mut ffi::AVIOContext);

impl OutputFile {
    fn open(path: &CStr) -> Result<Self, MuxError> {
        let mut io = std::ptr::null_mut();
        let code = unsafe { ffi::avio_open(&mut io, path.as_ptr(), ffi::AVIO_FLAG_WRITE as i32) };
        if code < 0 {
            return Err(RsmpegError::AVError(code).into());
        }
        Ok(Self(io))
    }

    fn close(mut self) -> Result<(), MuxError> {
        let code = unsafe { ffi::avio_closep(&mut self.0) };
        if code < 0 {
            return Err(RsmpegError::AVError(code).into());
        }
        Ok(())
    }
}

impl Drop for OutputFile {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { ffi::avio_closep(&mut self.0) };
        }
    }
}

fn add_video_stream(
    output: &mut AVFormatContextOutput,
    format: &VideoFormat,
) -> Result<(), MuxError> {
    let mut stream = output.new_stream();
    stream.set_time_base(VIDEO_TIME_BASE);
    let mut codecpar = stream.codecpar_mut();
    let par = unsafe { &mut *codecpar.as_mut_ptr() };
    par.codec_type = ffi::AVMEDIA_TYPE_VIDEO;
    par.codec_id = match format.codec {
        VideoCodec::Av1 => ffi::AV_CODEC_ID_AV1,
        VideoCodec::Hevc => ffi::AV_CODEC_ID_HEVC,
    };
    if format.codec == VideoCodec::Hevc {
        par.codec_tag = u32::from_le_bytes(*b"hvc1");
    }
    par.width = i32::try_from(format.width).map_err(RsmpegError::TryFromIntError)?;
    par.height = i32::try_from(format.height).map_err(RsmpegError::TryFromIntError)?;
    par.format = if format.ten_bit {
        ffi::AV_PIX_FMT_YUV420P10LE
    } else {
        ffi::AV_PIX_FMT_YUV420P
    };
    if !format.extradata.is_empty() {
        let size = format.extradata.len();
        let padded = size + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
        let data = unsafe { ffi::av_mallocz(padded) }.cast::<u8>();
        if data.is_null() {
            return Err(RsmpegError::AVError(ffi::AVERROR(ffi::ENOMEM)).into());
        }
        unsafe { std::ptr::copy_nonoverlapping(format.extradata.as_ptr(), data, size) };
        par.extradata = data;
        par.extradata_size = i32::try_from(size).map_err(RsmpegError::TryFromIntError)?;
    }
    Ok(())
}

fn write_video(
    output: &mut AVFormatContextOutput,
    packet: Option<&VideoPacket>,
    start: Timestamp,
    base: AVRational,
) -> Result<(), MuxError> {
    let Some(source) = packet else { return Ok(()) };
    let mut packet = AVPacket::new();
    let size = i32::try_from(source.data.len()).map_err(RsmpegError::TryFromIntError)?;
    unsafe {
        let raw = packet.as_mut_ptr();
        if ffi::av_new_packet(raw, size) < 0 {
            return Err(RsmpegError::AVError(ffi::AVERROR(ffi::ENOMEM)).into());
        }
        std::ptr::copy_nonoverlapping(source.data.as_ptr(), (*raw).data, source.data.len());
    }
    packet.set_pts(ticks_since(source.pts, start));
    packet.set_dts(ticks_since(source.dts, start));
    packet.set_duration(i64::try_from(source.duration.as_nanos() / 100).unwrap_or(i64::MAX));
    if source.keyframe {
        packet.set_flags(ffi::AV_PKT_FLAG_KEY as i32);
    }
    packet.rescale_ts(TICKS, base);
    packet.set_stream_index(0);
    output.interleaved_write_frame(&mut packet)?;
    Ok(())
}

fn ticks_since(time: Timestamp, start: Timestamp) -> i64 {
    let delta = i128::from(time.ticks()) - i128::from(start.ticks());
    i64::try_from(delta).unwrap_or(if delta < 0 { i64::MIN } else { i64::MAX })
}

fn seconds(value: i64, base: AVRational) -> f64 {
    value as f64 * f64::from(base.num) / f64::from(base.den)
}

#[cfg(test)]
mod tests {
    use rsmpeg::avutil::ra;

    use super::*;

    #[test]
    fn times_are_relative_to_the_clip_start() {
        let start = Timestamp::from_ticks(1_000);
        assert_eq!(ticks_since(Timestamp::from_ticks(1_500), start), 500);
        assert_eq!(ticks_since(Timestamp::from_ticks(400), start), -600);
        assert_eq!(seconds(10_000_000, TICKS), 1.0);
        assert_eq!(seconds(48_000, ra(1, 48_000)), 1.0);
    }
}
