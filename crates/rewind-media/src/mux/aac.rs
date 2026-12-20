use rewind_core::audio::AudioFormat;
use rsmpeg::avcodec::{AVCodec, AVCodecContext, AVPacket};
use rsmpeg::avutil::{AVChannelLayout, AVFrame, ra};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::MuxError;
use crate::channel_layout;

const BIT_RATE: i64 = 320_000;

pub(super) struct EncodedAudio {
    pub name: &'static str,
    pub context: AVCodecContext,
    pub packets: Vec<AVPacket>,
}

/// Encodes interleaved f32 PCM to AAC. Packet timestamps count samples from the first one.
pub(super) fn encode(
    name: &'static str,
    pcm: &[f32],
    format: AudioFormat,
) -> Result<EncodedAudio, MuxError> {
    let codec = AVCodec::find_encoder(ffi::AV_CODEC_ID_AAC).ok_or(MuxError::NoAacEncoder)?;
    let rate = i32::try_from(format.sample_rate).map_err(RsmpegError::TryFromIntError)?;
    let channels = usize::from(format.channels);

    let mut context = AVCodecContext::new(&codec);
    context.set_sample_fmt(ffi::AV_SAMPLE_FMT_FLTP);
    context.set_sample_rate(rate);
    context
        .set_ch_layout(AVChannelLayout::from_nb_channels(i32::from(format.channels)).into_inner());
    context.set_bit_rate(BIT_RATE);
    context.set_time_base(ra(1, rate));
    context.set_flags(ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32);
    context.open(None)?;

    let frame_size = usize::try_from(context.frame_size).unwrap_or(1024).max(1);
    let mut packets = Vec::new();
    for (index, block) in pcm.chunks(frame_size * channels).enumerate() {
        let samples = block.len() / channels;
        if samples == 0 {
            continue;
        }
        let mut frame = AVFrame::new();
        frame.set_format(ffi::AV_SAMPLE_FMT_FLTP);
        frame.set_nb_samples(i32::try_from(samples).map_err(RsmpegError::TryFromIntError)?);
        frame.set_ch_layout(channel_layout::copy(&context.ch_layout)?);
        frame.set_sample_rate(rate);
        frame.set_pts(i64::try_from(index * frame_size).map_err(RsmpegError::TryFromIntError)?);
        frame.alloc_buffer()?;
        for channel in 0..channels {
            let plane = unsafe {
                std::slice::from_raw_parts_mut(frame.data[channel].cast::<f32>(), samples)
            };
            for (sample, target) in plane.iter_mut().enumerate() {
                *target = block[sample * channels + channel];
            }
        }
        context.send_frame(Some(&frame))?;
        drain(&mut context, &mut packets)?;
    }
    context.send_frame(None)?;
    drain(&mut context, &mut packets)?;
    Ok(EncodedAudio {
        name,
        context,
        packets,
    })
}

fn drain(context: &mut AVCodecContext, packets: &mut Vec<AVPacket>) -> Result<(), MuxError> {
    loop {
        match context.receive_packet() {
            Ok(packet) => packets.push(packet),
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
}
