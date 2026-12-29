use std::path::Path;

use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::av_rescale_q;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::{ShrinkError, c_path};
use crate::codec::{DecodeOn, decoder};

const MICROSECONDS: ffi::AVRational = ffi::AVRational {
    num: 1,
    den: ffi::AV_TIME_BASE as i32,
};
const DURATION_SLACK_US: i64 = 250_000;

/// Checks that `shrunk` can stand in for `original`: same length of every track, the same number
/// of audio tracks, AV1 video and Opus audio, and video that decodes at the start and near the end.
pub fn verify(original: &Path, shrunk: &Path) -> Result<(), ShrinkError> {
    let original = Summary::read(&mut AVFormatContextInput::open(&c_path(original)?)?);
    let mut input = AVFormatContextInput::open(&c_path(shrunk)?)?;
    let shrunk = Summary::read(&mut input);

    let mismatch = |what: String| Err(ShrinkError::Mismatch(what));
    if shrunk.video_codecs != [ffi::AV_CODEC_ID_AV1] {
        return mismatch(format!("video codecs {:?}", shrunk.video_codecs));
    }
    if shrunk.audio_codecs.len() != original.audio_codecs.len() {
        return mismatch(format!(
            "{} audio tracks instead of {}",
            shrunk.audio_codecs.len(),
            original.audio_codecs.len()
        ));
    }
    if shrunk
        .audio_codecs
        .iter()
        .any(|&c| c != ffi::AV_CODEC_ID_OPUS)
    {
        return mismatch(format!("audio codecs {:?}", shrunk.audio_codecs));
    }
    let unknown = |d: i64| d == ffi::AV_NOPTS_VALUE || d <= 0;
    if unknown(original.duration_us)
        || unknown(shrunk.duration_us)
        || shrunk.duration_us.abs_diff(original.duration_us) > DURATION_SLACK_US.unsigned_abs()
    {
        return mismatch(format!(
            "length {} µs instead of {} µs",
            shrunk.duration_us, original.duration_us
        ));
    }
    for (track, (length, wanted)) in shrunk
        .audio_lengths_us
        .iter()
        .zip(&original.audio_lengths_us)
        .enumerate()
    {
        if let (Some(length), Some(wanted)) = (length, wanted)
            && length + DURATION_SLACK_US < *wanted
        {
            return mismatch(format!(
                "audio track {track} is {length} µs instead of {wanted} µs"
            ));
        }
    }
    decodes_video(&mut input, 0)?;
    decodes_video(
        &mut input,
        shrunk.duration_us.saturating_sub(1_000_000).max(0),
    )
}

/// What a part of a clip should turn out to be.
pub(crate) struct Piece {
    pub seconds: f64,
    pub sounds: usize,
}

/// Checks that a part of a clip was written completely.
pub(crate) fn verify_piece(clip: &Path, expected: &Piece) -> Result<(), ShrinkError> {
    let mut input = AVFormatContextInput::open(&c_path(clip)?)?;
    let summary = Summary::read(&mut input);
    let duration_us = (expected.seconds * 1_000_000.0) as i64;
    if summary.duration_us.abs_diff(duration_us) > DURATION_SLACK_US.unsigned_abs()
        || summary.video_codecs.len() != 1
        || summary.audio_codecs.len() != expected.sounds
    {
        return Err(ShrinkError::Mismatch(format!(
            "{} µs with {} audio tracks instead of {duration_us} µs with {}",
            summary.duration_us,
            summary.audio_codecs.len(),
            expected.sounds
        )));
    }
    decodes_video(&mut input, 0)?;
    decodes_video(&mut input, duration_us.saturating_sub(1_000_000).max(0))
}

/// Whether a clip is already AV1 with Opus audio, so shrinking it again gains little.
pub fn is_shrunk(clip: &Path) -> Result<bool, ShrinkError> {
    let summary = Summary::read(&mut AVFormatContextInput::open(&c_path(clip)?)?);
    Ok(summary.video_codecs == [ffi::AV_CODEC_ID_AV1]
        && summary
            .audio_codecs
            .iter()
            .all(|&c| c == ffi::AV_CODEC_ID_OPUS))
}

struct Summary {
    duration_us: i64,
    video_codecs: Vec<ffi::AVCodecID>,
    audio_codecs: Vec<ffi::AVCodecID>,
    /// None when the file does not say.
    audio_lengths_us: Vec<Option<i64>>,
}

impl Summary {
    fn read(input: &mut AVFormatContextInput) -> Self {
        let codecs = |kind| {
            input
                .streams()
                .iter()
                .filter(|s| s.codecpar().codec_type == kind)
                .map(|s| s.codecpar().codec_id)
                .collect()
        };
        let lengths = input
            .streams()
            .iter()
            .filter(|s| s.codecpar().codec_type == ffi::AVMEDIA_TYPE_AUDIO)
            .map(|s| {
                (s.duration != ffi::AV_NOPTS_VALUE)
                    .then(|| av_rescale_q(s.duration, s.time_base, MICROSECONDS))
            })
            .collect();
        Self {
            duration_us: input.duration,
            video_codecs: codecs(ffi::AVMEDIA_TYPE_VIDEO),
            audio_codecs: codecs(ffi::AVMEDIA_TYPE_AUDIO),
            audio_lengths_us: lengths,
        }
    }
}

fn decodes_video(input: &mut AVFormatContextInput, at_us: i64) -> Result<(), ShrinkError> {
    let (index, mut decoder) = {
        let Some((index, stream)) = input
            .streams()
            .iter()
            .enumerate()
            .find(|(_, s)| s.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO)
        else {
            return Err(ShrinkError::NoVideo);
        };
        let on = DecodeOn::Processor(c"1");
        (index, decoder(&stream.codecpar(), stream.time_base, on)?)
    };
    input.seek(-1, at_us, ffi::AVSEEK_FLAG_BACKWARD as i32)?;
    while let Some(packet) = input.read_packet()? {
        if usize::try_from(packet.stream_index).ok() != Some(index) {
            continue;
        }
        decoder.send_packet(Some(&packet))?;
        match decoder.receive_frame() {
            Ok(_) => return Ok(()),
            Err(RsmpegError::DecoderDrainError) => {}
            Err(error) => return Err(error.into()),
        }
    }
    decoder.send_packet(None)?;
    match decoder.receive_frame() {
        Ok(_) => Ok(()),
        Err(_) => Err(ShrinkError::Mismatch(format!(
            "no video frame at {at_us} µs"
        ))),
    }
}
