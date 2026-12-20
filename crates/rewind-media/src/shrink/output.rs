use std::ffi::CStr;

use rsmpeg::avcodec::{AVCodecContext, AVPacket};
use rsmpeg::avformat::{AVFormatContextOutput, AVStreamRef};
use rsmpeg::avutil::{AVDictionary, AVRational};
use rsmpeg::error::RsmpegError;

use super::ShrinkError;

pub(crate) struct Output {
    context: AVFormatContextOutput,
    streams: usize,
    time_bases: Vec<AVRational>,
}

impl Output {
    pub fn create(path: &CStr) -> Result<Self, ShrinkError> {
        Ok(Self {
            context: AVFormatContextOutput::builder()
                .format_name(c"mp4")
                .filename(path)
                .build()?,
            streams: 0,
            time_bases: Vec::new(),
        })
    }

    pub fn stream_count(&self) -> usize {
        self.streams
    }

    /// Adds a stream for `encoder` that keeps the source stream's title, handler and default flag.
    pub fn add_stream(
        &mut self,
        source: &AVStreamRef,
        encoder: &AVCodecContext,
    ) -> Result<(), ShrinkError> {
        let metadata = source.metadata().map(|m| (*m).clone());
        let disposition = source.disposition;
        let mut stream = self.context.new_stream();
        stream.set_codecpar(encoder.extract_codecpar());
        stream.set_time_base(encoder.time_base);
        stream.set_metadata(metadata);
        stream.set_disposition(disposition);
        self.streams += 1;
        Ok(())
    }

    pub fn start(&mut self) -> Result<(), ShrinkError> {
        let mut options = Some(AVDictionary::new(c"movflags", c"+faststart", 0));
        self.context.write_header(&mut options)?;
        self.time_bases = self.context.streams().iter().map(|s| s.time_base).collect();
        Ok(())
    }

    pub fn write(
        &mut self,
        mut packet: AVPacket,
        from: AVRational,
        index: usize,
    ) -> Result<(), ShrinkError> {
        let to = self.time_bases[index];
        packet.rescale_ts(from, to);
        packet.set_stream_index(i32::try_from(index).map_err(RsmpegError::TryFromIntError)?);
        self.context.interleaved_write_frame(&mut packet)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), ShrinkError> {
        self.context.write_trailer()?;
        Ok(())
    }
}
