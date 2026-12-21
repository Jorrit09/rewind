use std::cell::RefCell;

use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVDictionary, AVFrame, AVHWDeviceContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::ThumbnailError;
use crate::shrink::gpu;

/// More threads only decode frames ahead that are thrown away after the next seek.
const DECODER_THREADS: &std::ffi::CStr = c"1";

thread_local! {
    /// Opening the graphics card takes longer than making a whole clip's pictures, so each thread keeps its device.
    static DEVICE: RefCell<Option<AVHWDeviceContext>> = const { RefCell::new(None) };
}

pub(super) struct Video {
    index: usize,
    decoder: AVCodecContext,
    on_gpu: bool,
}

impl Video {
    pub fn open(input: &AVFormatContextInput, on_gpu: bool) -> Result<Self, ThumbnailError> {
        let (index, stream) = input
            .streams()
            .iter()
            .enumerate()
            .find(|(_, stream)| stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO)
            .ok_or(ThumbnailError::NoVideo)?;
        let codecpar = stream.codecpar();
        let codec = if on_gpu {
            gpu::hardware_decoder(
                codecpar.codec_id,
                ffi::AV_PIX_FMT_D3D11,
                ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX,
            )
            .and_then(AVCodec::find_decoder_by_name)
        } else {
            AVCodec::find_decoder(codecpar.codec_id)
        }
        .ok_or(ThumbnailError::Missing("decoder"))?;
        let mut decoder = AVCodecContext::new(&codec);
        decoder.apply_codecpar(&codecpar)?;
        decoder.set_pkt_timebase(stream.time_base);
        if on_gpu {
            decoder.set_hw_device_ctx(device()?);
        }
        decoder.open(Some(AVDictionary::new(c"threads", DECODER_THREADS, 0)))?;
        Ok(Self {
            index,
            decoder,
            on_gpu,
        })
    }

    pub fn on_gpu(&self) -> bool {
        self.on_gpu
    }

    /// The first frame that decodes from the keyframe at or before `at_us`, in memory.
    pub fn frame_at(
        &mut self,
        input: &mut AVFormatContextInput,
        at_us: i64,
    ) -> Result<Option<AVFrame>, ThumbnailError> {
        input.seek(-1, at_us, ffi::AVSEEK_FLAG_BACKWARD as i32)?;
        self.decoder.flush_buffers();
        while let Some(packet) = input.read_packet()? {
            if usize::try_from(packet.stream_index).ok() != Some(self.index) {
                continue;
            }
            self.decoder.send_packet(Some(&packet))?;
            match self.decoder.receive_frame() {
                Ok(frame) => return self.in_memory(frame).map(Some),
                Err(RsmpegError::DecoderDrainError) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.decoder.send_packet(None)?;
        match self.decoder.receive_frame() {
            Ok(frame) => self.in_memory(frame).map(Some),
            Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn in_memory(&self, frame: AVFrame) -> Result<AVFrame, ThumbnailError> {
        if frame.hw_frames_ctx.is_null() {
            if self.on_gpu {
                return Err(ThumbnailError::Missing("decoding on the graphics card"));
            }
            return Ok(frame);
        }
        let mut copy = AVFrame::new();
        copy.hwframe_transfer_data(&frame)?;
        Ok(copy)
    }
}

fn device() -> Result<AVHWDeviceContext, ThumbnailError> {
    DEVICE.with_borrow_mut(|device| {
        if let Some(device) = device {
            return Ok(device.clone());
        }
        let created = AVHWDeviceContext::create(ffi::AV_HWDEVICE_TYPE_D3D11VA, None, None, 0)?;
        Ok(device.insert(created).clone())
    })
}
