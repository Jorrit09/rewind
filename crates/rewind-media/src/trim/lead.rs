use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rsmpeg::avcodec::{AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::plan::{Plan, is_key};
use super::{TrimError, header};
use crate::packet;
use crate::shrink::decode::{self, Converter};
use crate::shrink::encoder::{self, Choice, Picture};
use crate::shrink::gpu;
use crate::source;

/// The start of a piece, encoded again up to the first keyframe that can be copied.
pub(super) struct Lead {
    pub packets: Vec<AVPacket>,
    /// The parameters of the original with the decoder configuration of the new part.
    pub codecpar: AVCodecParameters,
}

impl Lead {
    /// Works on the processor when the graphics card cannot do it or `on_gpu` is false.
    pub fn encode(
        clip: &Path,
        plan: &Plan,
        stop: &AtomicBool,
        on_gpu: bool,
    ) -> Result<Self, TrimError> {
        match Self::try_encode(clip, plan, stop, on_gpu) {
            Err(error)
                if on_gpu && !matches!(error, TrimError::Stopped | TrimError::Unsupported) =>
            {
                tracing::info!("not trimming on the graphics card: {error}");
                Self::try_encode(clip, plan, stop, false)
            }
            result => result,
        }
    }

    fn try_encode(
        clip: &Path,
        plan: &Plan,
        stop: &AtomicBool,
        on_gpu: bool,
    ) -> Result<Self, TrimError> {
        let mut input = source::open(clip)?;
        source::keep_streams(&mut input, |stream| stream == plan.video);
        let from = source::seconds(plan.start, plan.time_base) - source::start(&input);
        source::seek(&mut input, from)?;
        // The decoder uses `_frames` until it is gone, so it is declared after them.
        let (_frames, mut decoder, mut encoder, mut converter, mut codecpar) = {
            let stream = &input.streams()[plan.video];
            let codecpar = stream.codecpar().clone();
            let choices = choices(&codecpar).ok_or(TrimError::Unsupported)?;
            let frames = on_gpu.then(|| gpu::frames(&codecpar)).flatten();
            let picture = Picture::of(&codecpar, plan.time_base, encoder::average_fps(stream));
            let choice = &choices[usize::from(frames.is_none())];
            let (encoder, pixel_format) = encoder::open(
                &picture,
                frames.as_ref().map(|(_, frames)| frames),
                std::slice::from_ref(choice),
            )?;
            let decoder = decode::open(&codecpar, plan.time_base, frames.as_ref())?;
            (
                frames,
                decoder,
                encoder,
                Converter::new(pixel_format),
                codecpar,
            )
        };

        let mut packets = Vec::new();
        'read: loop {
            if stop.load(Ordering::Relaxed) {
                return Err(TrimError::Stopped);
            }
            let packet = loop {
                match input.read_packet()? {
                    Some(packet) if usize::try_from(packet.stream_index) != Ok(plan.video) => {}
                    packet => break packet,
                }
            };
            match packet {
                Some(mut packet) => {
                    // Pictures before the start of the clip are only there to decode the others.
                    packet.set_flags(packet.flags & !(ffi::AV_PKT_FLAG_DISCARD as i32));
                    decoder.send_packet(Some(&packet))?;
                }
                None => decoder.send_packet(None)?,
            }
            loop {
                let mut frame = match decoder.receive_frame() {
                    Ok(frame) => frame,
                    Err(RsmpegError::DecoderDrainError) => break,
                    Err(RsmpegError::DecoderFlushedError) => break 'read,
                    Err(error) => return Err(error.into()),
                };
                let shown = frame.best_effort_timestamp;
                if shown == ffi::AV_NOPTS_VALUE || shown < plan.first {
                    continue;
                }
                if shown >= plan.lead_end() || plan.is_past(shown, plan.time_base) {
                    break 'read;
                }
                frame.set_pts(shown.max(plan.start));
                frame.set_pict_type(ffi::AV_PICTURE_TYPE_NONE);
                encoder.send_frame(Some(&converter.convert(frame)?))?;
                receive(&mut encoder, &mut packets)?;
            }
        }
        encoder.send_frame(None)?;
        receive(&mut encoder, &mut packets)?;
        finish(&mut packets, plan, &mut codecpar, &encoder)?;
        Ok(Self { packets, codecpar })
    }
}

fn receive(encoder: &mut AVCodecContext, packets: &mut Vec<AVPacket>) -> Result<(), TrimError> {
    loop {
        match encoder.receive_packet() {
            Ok(packet) => packets.push(packet),
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Makes the new packets fit in front of the copied ones.
fn finish(
    packets: &mut [AVPacket],
    plan: &Plan,
    codecpar: &mut AVCodecParameters,
    encoder: &AVCodecContext,
) -> Result<(), TrimError> {
    let configuration = unsafe { packet::slice(encoder.extradata, encoder.extradata_size) };
    let raw = unsafe { &mut *codecpar.as_mut_ptr() };
    packet::set_extradata(raw, configuration)?;
    if raw.codec_id == ffi::AV_CODEC_ID_HEVC && plan.keyframe.is_some() {
        // Says that the configuration changes along the way; FFmpeg leaves the second out otherwise.
        raw.codec_tag = u32::from_le_bytes(*b"hev1");
    }
    let start = header::of(codecpar);
    let last = packets.len().checked_sub(1).ok_or(TrimError::Empty)?;
    let end = if plan.keyframe.is_some() || plan.end != i64::MAX {
        Some(plan.lead_end())
    } else {
        None
    };
    for (index, packet) in packets.iter_mut().enumerate() {
        if is_key(packet) && !header::is_in(codecpar.codec_id, packet) {
            *packet = packet::prefixed(packet, start)?;
        }
        packet.set_dts(packet.pts - plan.delay);
        if let Some(end) = end.filter(|_| index == last) {
            packet.set_duration(end - packet.pts);
        }
    }
    Ok(())
}

/// The encoders for the codec of a clip, on the graphics card and on the processor. They lose
/// nothing that can be seen, as they only make a second or so.
fn choices(codecpar: &ffi::AVCodecParameters) -> Option<[Choice; 2]> {
    let format = unsafe { ffi::av_pix_fmt_desc_get(codecpar.format).as_ref() }?;
    if (format.log2_chroma_w, format.log2_chroma_h) != (1, 1) {
        return None;
    }
    let (cuda, processor): ((_, &[_]), (_, &[_])) = match codecpar.codec_id {
        ffi::AV_CODEC_ID_AV1 => (
            (
                c"av1_nvenc",
                &[(c"qp", c"40"), QUALITY, PRESET, FIXED, NO_B_FRAMES],
            ),
            (c"libsvtav1", &[(c"crf", c"12"), (c"preset", c"10")]),
        ),
        ffi::AV_CODEC_ID_HEVC => (
            (
                c"hevc_nvenc",
                &[(c"qp", c"12"), QUALITY, PRESET, FIXED, NO_B_FRAMES],
            ),
            (
                c"libx265",
                &[
                    (c"crf", c"12"),
                    (c"preset", c"superfast"),
                    (c"x265-params", c"log-level=error"),
                    NO_B_FRAMES,
                ],
            ),
        ),
        ffi::AV_CODEC_ID_H264 => (
            (
                c"h264_nvenc",
                &[(c"qp", c"14"), QUALITY, PRESET, FIXED, NO_B_FRAMES],
            ),
            (
                c"libx264",
                &[(c"crf", c"12"), (c"preset", c"superfast"), NO_B_FRAMES],
            ),
        ),
        _ => return None,
    };
    Some([
        Choice {
            name: cuda.0,
            cuda: true,
            pixel_format: ffi::AV_PIX_FMT_CUDA,
            options: cuda.1,
        },
        Choice {
            name: processor.0,
            cuda: false,
            pixel_format: codecpar.format,
            options: processor.1,
        },
    ])
}

type Setting = (&'static std::ffi::CStr, &'static std::ffi::CStr);
const PRESET: Setting = (c"preset", c"p3");
const QUALITY: Setting = (c"tune", c"hq");
const FIXED: Setting = (c"rc", c"constqp");
const NO_B_FRAMES: Setting = (c"bf", c"0");
