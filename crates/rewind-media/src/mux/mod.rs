mod aac;

use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rewind_core::audio::{AudioFormat, GAME_TRACK, MICROPHONE_TRACK, OTHER_TRACK, SYSTEM_TRACK};
use rewind_core::buffer::{AudioPacket, Clip, VideoPacket};
use rewind_core::time::Timestamp;
use rsmpeg::avcodec::AVPacket;
use rsmpeg::avformat::AVFormatContextOutput;
use rsmpeg::avutil::{AVDictionary, AVRational};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use crate::audio::{Sources, arrange, fill_gaps, split};
use crate::encoder::{VideoCodec, VideoFormat};
use crate::mp4::Mp4File;
use crate::packet;
use crate::save::SAVER_THREAD;

const TICKS: AVRational = AVRational {
    num: 1,
    den: 10_000_000,
};
const WRITE_BYTES_PER_SECOND: f64 = 150_000_000.0;
/// When more clips wait to be saved, which all stay in memory until then.
const HURRIED_BYTES_PER_SECOND: f64 = 400_000_000.0;
const PACE_SLACK: Duration = Duration::from_millis(20);
const PACE_BURST: Duration = Duration::from_millis(250);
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
    #[error("encoding the sound crashed")]
    Crashed,
    #[error("the reserved index is too small")]
    IndexTooSmall,
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

pub fn write_mp4(
    path: &Path,
    clip: &Clip<Arc<VideoFormat>>,
    audio_format: AudioFormat,
) -> Result<(), MuxError> {
    write_mp4_on(path, clip, audio_format, Pace::default())
}

/// How much a save may ask of the pc.
#[derive(Clone, Copy)]
pub(crate) struct Pace<'a> {
    /// Runs first on every thread that helps.
    pub on_thread_start: &'a (dyn Fn() + Sync),
    pub hurry: &'a (dyn Fn() -> bool + Sync),
}

impl Default for Pace<'_> {
    fn default() -> Self {
        Self {
            on_thread_start: &|| {},
            hurry: &|| false,
        }
    }
}

pub(crate) fn write_mp4_on(
    path: &Path,
    clip: &Clip<Arc<VideoFormat>>,
    audio_format: AudioFormat,
    pace: Pace<'_>,
) -> Result<(), MuxError> {
    let (Some(start), Some(end)) = (clip.start(), clip.end()) else {
        return Err(MuxError::Empty);
    };
    let path = CString::new(path.to_str().ok_or(MuxError::Path)?).map_err(|_| MuxError::Path)?;
    let path = path.as_c_str();

    let started = Instant::now();
    let tracks = if clip.audio.is_empty() {
        Vec::new()
    } else {
        arrange(sources(&clip.audio, audio_format, start, end))
    };
    let audio = std::thread::scope(|scope| {
        let threads: Vec<_> = tracks
            .iter()
            .map(|track| {
                // The name tells that a crash here only costs this clip.
                std::thread::Builder::new()
                    .name(SAVER_THREAD.to_owned())
                    .spawn_scoped(scope, move || {
                        (pace.on_thread_start)();
                        aac::encode(track.name, &track.pcm, audio_format)
                    })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| match thread.map(|thread| thread.join()) {
                Ok(Ok(result)) => result,
                Ok(Err(_)) | Err(_) => Err(MuxError::Crashed),
            })
            .collect::<Result<Vec<_>, _>>()
    })?;

    let audio_done = Instant::now();
    let reserve = reserved_index_size(clip.video.len(), &audio);
    let mut rewritten = false;
    match write_file(path, clip, &audio, start, pace, Layout::Reserved(reserve)) {
        Err(MuxError::IndexTooSmall) => {
            rewritten = true;
            write_file(path, clip, &audio, start, pace, Layout::Rewrite)?;
        }
        result => result?,
    }
    tracing::info!(
        audio_ms = audio_done.duration_since(started).as_millis(),
        write_ms = audio_done.elapsed().as_millis(),
        rewritten,
        "clip written"
    );
    Ok(())
}

fn sources(
    audio: &[Vec<AudioPacket>],
    format: AudioFormat,
    start: Timestamp,
    end: Timestamp,
) -> Sources {
    let packets = |track: usize| audio.get(track).map_or(&[][..], Vec::as_slice);
    let system = fill_gaps(packets(SYSTEM_TRACK), format, start, end);
    let (game, other) = (packets(GAME_TRACK), packets(OTHER_TRACK));
    let microphone = packets(MICROPHONE_TRACK);
    Sources {
        split: split(&system, game, other, format, start, end),
        microphone: (!microphone.is_empty()).then(|| fill_gaps(microphone, format, start, end)),
        system,
    }
}

#[derive(Debug, Clone, Copy)]
enum Layout {
    Reserved(usize),
    Rewrite,
}

fn reserved_index_size(video_packets: usize, audio: &[aac::EncodedAudio]) -> usize {
    let audio_packets: usize = audio.iter().map(|track| track.packets.len()).sum();
    16_384 + video_packets * 48 + audio_packets * 24
}

fn write_file(
    path: &CStr,
    clip: &Clip<Arc<VideoFormat>>,
    audio: &[aac::EncodedAudio],
    start: Timestamp,
    pace: Pace<'_>,
    layout: Layout,
) -> Result<(), MuxError> {
    let mut output = Mp4File::create(path)?;
    let written = write_streams(&mut output, clip, audio, start, pace, layout);
    let closed = output.close();
    written?;
    Ok(closed?)
}

fn write_streams(
    output: &mut AVFormatContextOutput,
    clip: &Clip<Arc<VideoFormat>>,
    audio: &[aac::EncodedAudio],
    start: Timestamp,
    pace: Pace<'_>,
    layout: Layout,
) -> Result<(), MuxError> {
    let end = clip.end().ok_or(MuxError::Empty)?;
    add_video_stream(output, &clip.config)?;
    for (index, track) in audio.iter().enumerate() {
        let mut stream = output.new_stream();
        stream.codecpar_mut().from_context(&track.context);
        stream.set_time_base(track.context.time_base);
        let name = CString::new(track.name).map_err(|_| MuxError::Path)?;
        stream.set_metadata(Some(AVDictionary::new(c"title", &name, 0).set(
            c"handler_name",
            &name,
            0,
        )));
        stream.set_disposition(if index == 0 {
            ffi::AV_DISPOSITION_DEFAULT as i32
        } else {
            0
        });
    }
    let mut options = Some(match layout {
        Layout::Reserved(size) => {
            let size = CString::new(size.to_string()).map_err(|_| MuxError::Path)?;
            AVDictionary::new(c"moov_size", &size, 0)
        }
        Layout::Rewrite => AVDictionary::new(c"movflags", c"+faststart", 0),
    });
    output.write_header(&mut options)?;

    let video_base = output.streams()[0].time_base;
    let audio_bases: Vec<_> = (1..=audio.len())
        .map(|i| output.streams()[i].time_base)
        .collect();

    let mut video = clip.video.iter().peekable();
    let mut pacer = Pacer::new(pace);
    let mut tracks: Vec<_> = audio
        .iter()
        .zip(audio_bases)
        .map(|(track, base)| {
            (
                track.context.time_base,
                base,
                track.packets.iter().peekable(),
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
        let video_first = match (next_video, next_audio) {
            (Some(v), Some((_, a))) => v <= a,
            (Some(_), None) => true,
            _ => false,
        };
        if video_first {
            let packet = video.next();
            let until = video.peek().is_none().then_some(end);
            write_video(output, packet, until, start, video_base, &mut pacer)?;
            continue;
        }
        match next_audio {
            Some((index, _)) => {
                let (from, to, packets) = &mut tracks[index];
                if let Some(source) = packets.next() {
                    let mut packet = reference(source)?;
                    packet.rescale_ts(*from, *to);
                    packet.set_stream_index(
                        i32::try_from(index + 1).map_err(RsmpegError::TryFromIntError)?,
                    );
                    output.interleaved_write_frame(&mut packet)?;
                }
            }
            None => break,
        }
    }
    match output.write_trailer() {
        Err(RsmpegError::AVError(code))
            if code == ffi::AVERROR(ffi::EINVAL) && matches!(layout, Layout::Reserved(_)) =>
        {
            Err(MuxError::IndexTooSmall)
        }
        result => Ok(result?),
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
        packet::set_extradata(par, &format.extradata)?;
    }
    Ok(())
}

fn write_video(
    output: &mut AVFormatContextOutput,
    packet: Option<&VideoPacket>,
    shown_until: Option<Timestamp>,
    start: Timestamp,
    base: AVRational,
    pacer: &mut Pacer<'_>,
) -> Result<(), MuxError> {
    let Some(source) = packet else { return Ok(()) };
    pacer.wrote(source.data.len());
    let mut packet = packet::with_bytes(&source.data)?;
    packet.set_pts(ticks_since(source.pts, start));
    packet.set_dts(ticks_since(source.dts, start));
    let duration = shown_until.map_or(source.duration, |until| {
        source.duration.max(until.duration_since(source.pts))
    });
    packet.set_duration(i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX));
    if source.keyframe {
        packet.set_flags(ffi::AV_PKT_FLAG_KEY as i32);
    }
    packet.rescale_ts(TICKS, base);
    packet.set_stream_index(0);
    output.interleaved_write_frame(&mut packet)?;
    Ok(())
}

struct Pacer<'a> {
    pace: Pace<'a>,
    started: Instant,
    /// How long writing should have taken.
    due: Duration,
}

impl<'a> Pacer<'a> {
    fn new(pace: Pace<'a>) -> Self {
        Self {
            pace,
            started: Instant::now(),
            due: Duration::ZERO,
        }
    }

    fn wrote(&mut self, bytes: usize) {
        let speed = if (self.pace.hurry)() {
            HURRIED_BYTES_PER_SECOND
        } else {
            WRITE_BYTES_PER_SECOND
        };
        self.due += Duration::from_secs_f64(bytes as f64 / speed);
        let elapsed = self.started.elapsed();
        if let Some(behind) = elapsed.checked_sub(self.due + PACE_BURST) {
            self.started += behind;
        }
        if let Some(ahead) = self.due.checked_sub(self.started.elapsed())
            && ahead > PACE_SLACK
        {
            std::thread::sleep(ahead);
        }
    }
}

fn reference(source: &AVPacket) -> Result<AVPacket, MuxError> {
    let mut packet = AVPacket::new();
    let code = unsafe { ffi::av_packet_ref(packet.as_mut_ptr(), source.as_ptr()) };
    if code < 0 {
        return Err(RsmpegError::AVError(code).into());
    }
    Ok(packet)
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
