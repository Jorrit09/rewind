use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::avutil::{AVFrame, ra};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::output::Output;
use super::{ShrinkError, ShrinkSettings, drain};
use crate::channel_layout;

const SAMPLE_RATE: i32 = 48_000;
const MAX_CHANNELS: usize = 8;

pub(crate) struct AudioTranscoder {
    pub index: usize,
    decoder: AVCodecContext,
    encoder: AVCodecContext,
    channels: usize,
    frame_size: usize,
    pending: Vec<f32>,
    next_pts: Option<i64>,
}

impl AudioTranscoder {
    pub fn open(
        stream: &AVStreamRef,
        index: usize,
        settings: ShrinkSettings,
    ) -> Result<Self, ShrinkError> {
        let codecpar = stream.codecpar();
        if codecpar.sample_rate != SAMPLE_RATE {
            return Err(ShrinkError::SampleRate(codecpar.sample_rate));
        }
        let decoder_codec =
            AVCodec::find_decoder(codecpar.codec_id).ok_or(ShrinkError::MissingCodec("audio"))?;
        let mut decoder = AVCodecContext::new(&decoder_codec);
        decoder.apply_codecpar(&codecpar)?;
        decoder.set_pkt_timebase(stream.time_base);
        decoder.open(None)?;

        let encoder_codec =
            AVCodec::find_encoder_by_name(c"libopus").ok_or(ShrinkError::MissingCodec("Opus"))?;
        let mut encoder = AVCodecContext::new(&encoder_codec);
        encoder.set_sample_fmt(ffi::AV_SAMPLE_FMT_FLT);
        encoder.set_sample_rate(SAMPLE_RATE);
        encoder.set_ch_layout(channel_layout::copy(&decoder.ch_layout)?);
        encoder.set_bit_rate(i64::from(settings.audio_bit_rate));
        encoder.set_time_base(ra(1, SAMPLE_RATE));
        encoder.set_flags(encoder.flags | ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
        encoder.open(None)?;

        let channels = usize::try_from(decoder.ch_layout().nb_channels)
            .unwrap_or(0)
            .max(1);
        if channels > MAX_CHANNELS {
            return Err(ShrinkError::MissingCodec("audio with more than 8 channels"));
        }
        let frame_size = usize::try_from(encoder.frame_size).unwrap_or(960).max(1);
        Ok(Self {
            index,
            decoder,
            encoder,
            channels,
            frame_size,
            pending: Vec::new(),
            next_pts: None,
        })
    }

    pub fn encoder(&self) -> &AVCodecContext {
        &self.encoder
    }

    /// Decodes `packet`, or flushes everything when it is `None`, and writes the Opus packets.
    pub fn push(
        &mut self,
        packet: Option<&AVPacket>,
        output: &mut Output,
    ) -> Result<(), ShrinkError> {
        self.decoder.send_packet(packet)?;
        loop {
            match self.decoder.receive_frame() {
                Ok(frame) => {
                    self.take(&frame)?;
                    self.encode_full(output)?;
                }
                Err(RsmpegError::DecoderDrainError) => return Ok(()),
                Err(RsmpegError::DecoderFlushedError) => break,
                Err(error) => return Err(error.into()),
            }
        }
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            self.encode(&rest, output)?;
        }
        self.encoder.send_frame(None)?;
        drain(&mut self.encoder, self.index, output)
    }

    fn take(&mut self, frame: &AVFrame) -> Result<(), ShrinkError> {
        if self.next_pts.is_none() {
            let pts = frame.best_effort_timestamp;
            let start = if pts == ffi::AV_NOPTS_VALUE {
                0
            } else {
                unsafe { ffi::av_rescale_q(pts, self.decoder.pkt_timebase, self.encoder.time_base) }
            };
            self.next_pts = Some(start);
        }
        let samples = usize::try_from(frame.nb_samples).unwrap_or(0);
        let planar = unsafe { ffi::av_sample_fmt_is_planar(frame.format) } != 0;
        if frame.format != ffi::AV_SAMPLE_FMT_FLTP && frame.format != ffi::AV_SAMPLE_FMT_FLT {
            return Err(ShrinkError::MissingCodec("audio sample format"));
        }
        self.pending.reserve(samples * self.channels);
        for sample in 0..samples {
            for channel in 0..self.channels {
                let value = unsafe {
                    if planar {
                        *frame.data[channel].cast::<f32>().add(sample)
                    } else {
                        *frame.data[0]
                            .cast::<f32>()
                            .add(sample * self.channels + channel)
                    }
                };
                self.pending.push(value);
            }
        }
        Ok(())
    }

    fn encode_full(&mut self, output: &mut Output) -> Result<(), ShrinkError> {
        let block = self.frame_size * self.channels;
        while self.pending.len() >= block {
            let pending = std::mem::take(&mut self.pending);
            let result = self.encode(&pending[..block], output);
            self.pending = pending;
            self.pending.drain(..block);
            result?;
        }
        Ok(())
    }

    fn encode(&mut self, interleaved: &[f32], output: &mut Output) -> Result<(), ShrinkError> {
        let samples = interleaved.len() / self.channels;
        if samples == 0 {
            return Ok(());
        }
        let pts = self.next_pts.unwrap_or(0);
        let mut frame = AVFrame::new();
        frame.set_format(ffi::AV_SAMPLE_FMT_FLT);
        frame.set_nb_samples(i32::try_from(samples).map_err(RsmpegError::TryFromIntError)?);
        frame.set_ch_layout(channel_layout::copy(&self.encoder.ch_layout)?);
        frame.set_sample_rate(SAMPLE_RATE);
        frame.set_pts(pts);
        frame.alloc_buffer()?;
        let target = unsafe {
            std::slice::from_raw_parts_mut(frame.data[0].cast::<f32>(), interleaved.len())
        };
        target.copy_from_slice(interleaved);
        self.next_pts = Some(pts + i64::try_from(samples).map_err(RsmpegError::TryFromIntError)?);
        self.encoder.send_frame(Some(&frame))?;
        drain(&mut self.encoder, self.index, output)
    }
}
