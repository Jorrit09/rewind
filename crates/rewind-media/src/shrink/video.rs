use rsmpeg::avcodec::{AVCodecContext, AVPacket};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::decode::{self, Converter};
use super::encoder::{self, Picture};
use super::frame_limit::FrameLimit;
use super::gpu;
use super::output::Output;
use super::{ShrinkError, ShrinkSettings, drain};

pub(crate) struct VideoTranscoder {
    pub index: usize,
    decoder: AVCodecContext,
    encoder: AVCodecContext,
    pub on_gpu: bool,
    _gpu_frames: Option<rsmpeg::avutil::AVHWFramesContext>,
    converter: Converter,
    limit: Option<FrameLimit>,
    last_pts: Option<i64>,
    preroll: Preroll,
}

/// Frames before the clip start are decoded but not kept. FFmpeg drops them itself, but its
/// AV1 decoder then also drops a shown frame whose picture was decoded in the preroll.
#[derive(Default)]
struct Preroll {
    seen: bool,
    start: Option<i64>,
}

impl Preroll {
    fn take(&mut self, packet: &mut AVPacket) {
        let discard = packet.flags & ffi::AV_PKT_FLAG_DISCARD as i32 != 0;
        self.seen |= discard;
        let pts = match packet.pts {
            ffi::AV_NOPTS_VALUE => packet.dts,
            pts => pts,
        };
        if !discard && pts != ffi::AV_NOPTS_VALUE {
            self.start = Some(self.start.map_or(pts, |start| start.min(pts)));
        }
        packet.set_flags(packet.flags & !(ffi::AV_PKT_FLAG_DISCARD as i32));
    }

    fn hides(&self, pts: i64) -> bool {
        self.seen && self.start.is_none_or(|start| pts < start)
    }
}

impl VideoTranscoder {
    pub fn open(
        stream: &AVStreamRef,
        index: usize,
        settings: ShrinkSettings,
        on_gpu: bool,
    ) -> Result<Self, ShrinkError> {
        let codecpar = stream.codecpar();
        let source_fps = encoder::average_fps(stream);
        let fps = match (source_fps, settings.max_fps) {
            (Some(source), Some(max)) => Some(source.min(f64::from(max))),
            (None, Some(max)) => Some(f64::from(max)),
            (source, None) => source,
        };
        let picture = Picture::of(&codecpar, stream.time_base, fps);
        let gpu = on_gpu.then(|| gpu::frames(&codecpar)).flatten();
        let choices = encoder::SMALL;
        let (gpu, (encoder, pixel_format)) = match gpu {
            Some(gpu) => match encoder::open(&picture, Some(&gpu.1), choices) {
                Ok(opened) => (Some(gpu), opened),
                Err(_) => (None, encoder::open(&picture, None, choices)?),
            },
            None => (None, encoder::open(&picture, None, choices)?),
        };

        let decoder = decode::open(&codecpar, stream.time_base, gpu.as_ref())?;

        let ticks_per_second = f64::from(stream.time_base.den) / f64::from(stream.time_base.num);
        let limit = settings
            .max_fps
            .filter(|_| ticks_per_second.is_finite() && ticks_per_second > 0.0)
            .map(|fps| FrameLimit::new(fps, ticks_per_second));

        Ok(Self {
            index,
            decoder,
            encoder,
            on_gpu: gpu.is_some(),
            _gpu_frames: gpu.map(|(_, frames)| frames),
            converter: Converter::new(pixel_format),
            limit,
            last_pts: None,
            preroll: Preroll::default(),
        })
    }

    pub fn encoder(&self) -> &AVCodecContext {
        &self.encoder
    }

    /// Decodes `packet`, or flushes everything when it is `None`, and writes what the encoder gives back.
    pub fn push(
        &mut self,
        mut packet: Option<&mut AVPacket>,
        output: &mut Output,
    ) -> Result<(), ShrinkError> {
        if let Some(packet) = packet.as_deref_mut() {
            self.preroll.take(packet);
        }
        self.decoder.send_packet(packet.as_deref())?;
        loop {
            let mut frame = match self.decoder.receive_frame() {
                Ok(frame) => frame,
                Err(RsmpegError::DecoderDrainError) => return Ok(()),
                Err(RsmpegError::DecoderFlushedError) => break,
                Err(error) => return Err(error.into()),
            };
            let pts = match frame.best_effort_timestamp {
                ffi::AV_NOPTS_VALUE => match self.last_pts {
                    Some(last) => last + 1,
                    None => continue,
                },
                pts if self.last_pts.is_some_and(|last| pts <= last) => continue,
                pts => pts,
            };
            self.last_pts = Some(pts);
            if self.preroll.hides(pts) {
                continue;
            }
            if self.limit.as_mut().is_some_and(|limit| !limit.keep(pts)) {
                continue;
            }
            frame.set_pts(pts);
            let frame = self.converter.convert(frame)?;
            self.encoder.send_frame(Some(&frame))?;
            drain(&mut self.encoder, self.index, output)?;
        }
        self.encoder.send_frame(None)?;
        drain(&mut self.encoder, self.index, output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pts: i64, discard: bool) -> AVPacket {
        let mut packet = AVPacket::new();
        packet.set_pts(pts);
        packet.set_dts(pts);
        if discard {
            packet.set_flags(ffi::AV_PKT_FLAG_DISCARD as i32);
        }
        packet
    }

    #[test]
    fn frames_before_the_clip_start_are_hidden_but_still_decoded() {
        let mut preroll = Preroll::default();
        for (pts, discard) in [(-300, true), (-100, true), (0, false), (100, false)] {
            let mut packet = packet(pts, discard);
            preroll.take(&mut packet);
            assert_eq!(packet.flags & ffi::AV_PKT_FLAG_DISCARD as i32, 0);
        }
        assert!(preroll.hides(-100));
        assert!(!preroll.hides(0));
        assert!(!preroll.hides(100));
    }

    #[test]
    fn a_frame_from_the_preroll_waits_for_the_first_kept_packet() {
        let mut preroll = Preroll::default();
        preroll.take(&mut packet(-100, true));
        assert!(preroll.hides(-100));
        assert!(preroll.hides(0));
    }

    #[test]
    fn a_clip_without_preroll_keeps_every_frame() {
        let mut preroll = Preroll::default();
        preroll.take(&mut packet(ffi::AV_NOPTS_VALUE, false));
        assert!(!preroll.hides(-5));
    }
}
