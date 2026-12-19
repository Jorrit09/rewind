use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::avutil::{AVDictionary, AVFrame};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::output::Output;
use super::{ShrinkError, ShrinkSettings, drain};

const TARGET_FORMAT: ffi::AVPixelFormat = ffi::AV_PIX_FMT_YUV420P10LE;

pub(crate) struct VideoTranscoder {
    pub index: usize,
    decoder: AVCodecContext,
    encoder: AVCodecContext,
    converter: Option<(i32, SwsContext)>,
    last_pts: Option<i64>,
}

impl VideoTranscoder {
    pub fn open(
        stream: &AVStreamRef,
        index: usize,
        settings: ShrinkSettings,
    ) -> Result<Self, ShrinkError> {
        let codecpar = stream.codecpar();
        let decoder_codec =
            AVCodec::find_decoder(codecpar.codec_id).ok_or(ShrinkError::MissingCodec("video"))?;
        let mut decoder = AVCodecContext::new(&decoder_codec);
        decoder.apply_codecpar(&codecpar)?;
        decoder.set_pkt_timebase(stream.time_base);
        decoder.open(None)?;

        let encoder_codec = AVCodec::find_encoder_by_name(c"libsvtav1")
            .ok_or(ShrinkError::MissingCodec("SVT-AV1"))?;
        let mut encoder = AVCodecContext::new(&encoder_codec);
        encoder.set_width(codecpar.width);
        encoder.set_height(codecpar.height);
        encoder.set_pix_fmt(TARGET_FORMAT);
        encoder.set_time_base(stream.time_base);
        encoder.set_sample_aspect_ratio(codecpar.sample_aspect_ratio);
        if let Some(rate) = stream.guess_framerate().filter(|r| r.num > 0 && r.den > 0) {
            encoder.set_framerate(rate);
        }
        encoder.set_flags(encoder.flags | ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
        unsafe {
            let raw = encoder.as_mut_ptr();
            (*raw).color_range = codecpar.color_range;
            (*raw).color_primaries = codecpar.color_primaries;
            (*raw).color_trc = codecpar.color_trc;
            (*raw).colorspace = codecpar.color_space;
            (*raw).chroma_sample_location = codecpar.chroma_location;
        }
        encoder.open(Some(
            AVDictionary::new_int(c"crf", settings.crf.into(), 0).set_int(
                c"preset",
                settings.preset.into(),
                0,
            ),
        ))?;

        Ok(Self {
            index,
            decoder,
            encoder,
            converter: None,
            last_pts: None,
        })
    }

    pub fn encoder(&self) -> &AVCodecContext {
        &self.encoder
    }

    /// Decodes `packet`, or flushes everything when it is `None`, and writes what the encoder gives back.
    pub fn push(
        &mut self,
        packet: Option<&AVPacket>,
        output: &mut Output,
    ) -> Result<(), ShrinkError> {
        self.decoder.send_packet(packet)?;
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
            frame.set_pts(pts);
            let frame = self.convert(frame)?;
            self.encoder.send_frame(Some(&frame))?;
            drain(&mut self.encoder, self.index, output)?;
        }
        self.encoder.send_frame(None)?;
        drain(&mut self.encoder, self.index, output)
    }

    fn convert(&mut self, frame: AVFrame) -> Result<AVFrame, ShrinkError> {
        if frame.format == TARGET_FORMAT {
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
                TARGET_FORMAT,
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
        converted.set_format(TARGET_FORMAT);
        converted.set_width(frame.width);
        converted.set_height(frame.height);
        converted.alloc_buffer()?;
        converter.scale_frame(&frame, 0, frame.height, &mut converted)?;
        converted.set_pts(frame.pts);
        Ok(converted)
    }
}
