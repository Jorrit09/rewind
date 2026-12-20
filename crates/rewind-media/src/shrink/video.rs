use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::avutil::AVFrame;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::encoder::{self, Colors, Picture};
use super::frame_limit::FrameLimit;
use super::gpu;
use super::output::Output;
use super::{ShrinkError, ShrinkSettings, drain};

pub(crate) struct VideoTranscoder {
    pub index: usize,
    decoder: AVCodecContext,
    encoder: AVCodecContext,
    pixel_format: ffi::AVPixelFormat,
    pub on_gpu: bool,
    _gpu_frames: Option<rsmpeg::avutil::AVHWFramesContext>,
    converter: Option<(i32, SwsContext)>,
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
        let average = stream.avg_frame_rate;
        let source_fps = (average.num > 0 && average.den > 0)
            .then(|| f64::from(average.num) / f64::from(average.den));
        let fps = match (source_fps, settings.max_fps) {
            (Some(source), Some(max)) => Some(source.min(f64::from(max))),
            (None, Some(max)) => Some(f64::from(max)),
            (source, None) => source,
        };
        let picture = Picture {
            width: codecpar.width,
            height: codecpar.height,
            time_base: stream.time_base,
            fps,
            sample_aspect_ratio: codecpar.sample_aspect_ratio,
            colors: Colors {
                range: codecpar.color_range,
                primaries: codecpar.color_primaries,
                transfer: codecpar.color_trc,
                space: codecpar.color_space,
                chroma_location: codecpar.chroma_location,
            },
        };
        let gpu = on_gpu.then(|| gpu::frames(&codecpar)).flatten();
        let (gpu, (encoder, pixel_format)) = match gpu {
            Some(gpu) => match encoder::open(&picture, Some(&gpu.1)) {
                Ok(opened) => (Some(gpu), opened),
                Err(_) => (None, encoder::open(&picture, None)?),
            },
            None => (None, encoder::open(&picture, None)?),
        };

        let decoder_codec = match &gpu {
            Some((name, _)) => AVCodec::find_decoder_by_name(name),
            None => AVCodec::find_decoder(codecpar.codec_id),
        }
        .ok_or(ShrinkError::MissingCodec("video"))?;
        let mut decoder = AVCodecContext::new(&decoder_codec);
        decoder.apply_codecpar(&codecpar)?;
        if let Some((_, frames)) = &gpu {
            gpu::decode_into(&mut decoder, frames);
        }
        decoder.set_pkt_timebase(stream.time_base);
        decoder.open(None)?;

        let ticks_per_second = f64::from(stream.time_base.den) / f64::from(stream.time_base.num);
        let limit = settings
            .max_fps
            .filter(|_| ticks_per_second.is_finite() && ticks_per_second > 0.0)
            .map(|fps| FrameLimit::new(fps, ticks_per_second));

        Ok(Self {
            index,
            decoder,
            encoder,
            pixel_format,
            on_gpu: gpu.is_some(),
            _gpu_frames: gpu.map(|(_, frames)| frames),
            converter: None,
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
            let frame = self.convert(frame)?;
            self.encoder.send_frame(Some(&frame))?;
            drain(&mut self.encoder, self.index, output)?;
        }
        self.encoder.send_frame(None)?;
        drain(&mut self.encoder, self.index, output)
    }

    fn convert(&mut self, frame: AVFrame) -> Result<AVFrame, ShrinkError> {
        if frame.format == self.pixel_format {
            return Ok(frame);
        }
        let source = frame.format;
        if self
            .converter
            .as_ref()
            .is_none_or(|(format, _)| *format != source)
        {
            let context = SwsContext::get_context(
                frame.width,
                frame.height,
                source,
                frame.width,
                frame.height,
                self.pixel_format,
                ffi::SWS_BICUBIC,
                None,
                None,
                None,
            )
            .ok_or(ShrinkError::MissingCodec("pixel format conversion"))?;
            self.converter = Some((source, context));
        }
        let Some((_, converter)) = self.converter.as_mut() else {
            return Err(ShrinkError::MissingCodec("pixel format conversion"));
        };
        let mut converted = AVFrame::new();
        converted.set_format(self.pixel_format);
        converted.set_width(frame.width);
        converted.set_height(frame.height);
        converted.alloc_buffer()?;
        converter.scale_frame(&frame, 0, frame.height, &mut converted)?;
        converted.set_pts(frame.pts);
        Ok(converted)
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
