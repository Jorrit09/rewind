use std::ffi::CStr;

use rsmpeg::avcodec::{AVCodecContext, AVCodecParameters, AVPacket};
use rsmpeg::avformat::AVStreamRef;
use rsmpeg::avutil::{AVDictionary, AVRational};
use rsmpeg::error::RsmpegError;

use crate::mp4::Mp4File;
use crate::packet;

pub(crate) struct Output {
    context: Mp4File,
    streams: usize,
    time_bases: Vec<AVRational>,
}

impl Output {
    pub fn create(path: &CStr) -> Result<Self, RsmpegError> {
        Ok(Self {
            context: Mp4File::create(path)?,
            streams: 0,
            time_bases: Vec::new(),
        })
    }

    pub fn stream_count(&self) -> usize {
        self.streams
    }

    /// Adds a stream for `encoder` that keeps the source stream's title, handler, default flag
    /// and how it is turned.
    pub fn add_stream(
        &mut self,
        source: &AVStreamRef,
        encoder: &AVCodecContext,
    ) -> Result<(), RsmpegError> {
        let mut codecpar = encoder.extract_codecpar();
        packet::copy_display_matrix(&source.codecpar(), &mut codecpar)?;
        self.add(source, codecpar, encoder.time_base);
        Ok(())
    }

    pub fn add(&mut self, source: &AVStreamRef, codecpar: AVCodecParameters, base: AVRational) {
        let metadata = source.metadata().map(|m| (*m).clone());
        let disposition = source.disposition;
        let mut stream = self.context.new_stream();
        stream.set_codecpar(codecpar);
        stream.set_time_base(base);
        stream.set_metadata(metadata);
        stream.set_disposition(disposition);
        self.streams += 1;
    }

    pub fn start(&mut self) -> Result<(), RsmpegError> {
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
    ) -> Result<(), RsmpegError> {
        let to = self.time_bases[index];
        packet.rescale_ts(from, to);
        packet.set_stream_index(i32::try_from(index).map_err(RsmpegError::TryFromIntError)?);
        self.context.interleaved_write_frame(&mut packet)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), RsmpegError> {
        self.context.write_trailer()?;
        self.context.close()
    }
}
