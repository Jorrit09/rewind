mod audio;
mod output;
mod verify;
mod video;

use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

pub use verify::{is_shrunk, verify};

use audio::AudioTranscoder;
use output::Output;
use video::VideoTranscoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShrinkSettings {
    pub crf: u8,
    pub preset: u8,
    pub audio_bit_rate: u32,
}

impl ShrinkSettings {
    pub const STANDARD: Self = Self {
        crf: 26,
        preset: 8,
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
    let result = transcode(input, output, settings, stop);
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
                let video = VideoTranscoder::open(stream, target.stream_count(), settings)?;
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

    while let Some(packet) = source.read_packet()? {
        if stop.load(Ordering::Relaxed) {
            return Err(ShrinkError::Stopped);
        }
        let index = usize::try_from(packet.stream_index).unwrap_or(usize::MAX);
        match tracks.get_mut(index) {
            Some(Track::Video(video)) => video.push(Some(&packet), &mut target)?,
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
    target.finish()
}

pub(crate) fn c_path(path: &Path) -> Result<CString, ShrinkError> {
    CString::new(path.to_str().ok_or(ShrinkError::Path)?).map_err(|_| ShrinkError::Path)
}

pub(crate) fn drain(
    encoder: &mut rsmpeg::avcodec::AVCodecContext,
    index: usize,
    output: &mut Output,
) -> Result<(), ShrinkError> {
    loop {
        match encoder.receive_packet() {
            Ok(packet) => output.write(packet, encoder.time_base, index)?,
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
    }
}
