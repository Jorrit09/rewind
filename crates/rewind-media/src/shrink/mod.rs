mod audio;
pub(crate) mod verify;
mod video;

use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rsmpeg::avcodec::AVCodecContext;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

pub use verify::{is_shrunk, verify};

use audio::AudioTranscoder;
use video::VideoTranscoder;

use crate::codec::{self, Output, receive_packets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShrinkSettings {
    /// At most this many frames a second; `None` keeps every frame.
    pub max_fps: Option<u32>,
    pub audio_bit_rate: u32,
}

impl ShrinkSettings {
    pub const STANDARD: Self = Self {
        max_fps: None,
        audio_bit_rate: 192_000,
    };
}

#[derive(Debug, thiserror::Error)]
pub enum ShrinkError {
    #[error("shrinking was stopped")]
    Stopped,
    #[error("the path is not valid UTF-8 or contains a NUL")]
    Path,
    #[error("the clip has no video")]
    NoVideo,
    #[error("FFmpeg has no {0} codec")]
    MissingCodec(&'static str),
    #[error("audio at {0} Hz is not supported")]
    SampleRate(i32),
    #[error("the shrunk clip does not match the original: {0}")]
    Mismatch(String),
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

enum Track {
    Video(VideoTranscoder),
    Audio(AudioTranscoder),
    Skip,
}

/// Re-encodes `input` to AV1 with Opus audio at `output`, keeping every audio track.
/// A partly written `output` is removed when this fails or `stop` is set.
pub fn shrink(
    input: &Path,
    output: &Path,
    settings: ShrinkSettings,
    stop: &AtomicBool,
) -> Result<(), ShrinkError> {
    let mut on_gpu = false;
    let mut result = transcode(input, output, settings, stop, true, &mut on_gpu);
    if on_gpu && matches!(&result, Err(error) if !matches!(error, ShrinkError::Stopped)) {
        if let Err(error) = &result {
            tracing::info!("shrinking on the graphics card failed, using the processor: {error}");
        }
        let _ = std::fs::remove_file(output);
        result = transcode(input, output, settings, stop, false, &mut on_gpu);
    }
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

fn transcode(
    input: &Path,
    output: &Path,
    settings: ShrinkSettings,
    stop: &AtomicBool,
    try_gpu: bool,
    on_gpu: &mut bool,
) -> Result<(), ShrinkError> {
    let mut source = AVFormatContextInput::open(&c_path(input)?)?;
    let mut target = Output::create(&c_path(output)?)?;
    let mut tracks = Vec::new();
    let mut has_video = false;
    for stream in source.streams() {
        let codecpar = stream.codecpar();
        let track = match codecpar.codec_type {
            ffi::AVMEDIA_TYPE_VIDEO if !has_video => {
                has_video = true;
                let video =
                    VideoTranscoder::open(stream, target.stream_count(), settings, try_gpu)?;
                *on_gpu = video.on_gpu;
                target.add_stream(stream, video.encoder())?;
                Track::Video(video)
            }
            ffi::AVMEDIA_TYPE_AUDIO => {
                let audio = AudioTranscoder::open(stream, target.stream_count(), settings)?;
                target.add_stream(stream, audio.encoder())?;
                Track::Audio(audio)
            }
            _ => Track::Skip,
        };
        tracks.push(track);
    }
    if !has_video {
        return Err(ShrinkError::NoVideo);
    }
    target.start()?;

    while let Some(mut packet) = source.read_packet()? {
        if stop.load(Ordering::Relaxed) {
            return Err(ShrinkError::Stopped);
        }
        let index = usize::try_from(packet.stream_index).unwrap_or(usize::MAX);
        match tracks.get_mut(index) {
            Some(Track::Video(video)) => video.push(Some(&mut packet), &mut target)?,
            Some(Track::Audio(audio)) => audio.push(Some(&packet), &mut target)?,
            _ => {}
        }
    }
    for track in &mut tracks {
        match track {
            Track::Video(video) => video.push(None, &mut target)?,
            Track::Audio(audio) => audio.push(None, &mut target)?,
            Track::Skip => {}
        }
    }
    if let Some(lost) = tracks.iter().find_map(|track| match track {
        Track::Video(video) => video.lost(),
        _ => None,
    }) {
        return Err(ShrinkError::Mismatch(lost));
    }
    Ok(target.finish()?)
}

fn c_path(path: &Path) -> Result<CString, ShrinkError> {
    codec::c_path(path).ok_or(ShrinkError::Path)
}

/// Writes what the encoder has ready and says how many packets that were.
fn drain(
    encoder: &mut AVCodecContext,
    index: usize,
    output: &mut Output,
) -> Result<u64, ShrinkError> {
    let mut packets = 0;
    receive_packets(encoder, |packet, encoder| {
        packets += 1;
        output.write(packet, encoder.time_base, index)
    })?;
    Ok(packets)
}
