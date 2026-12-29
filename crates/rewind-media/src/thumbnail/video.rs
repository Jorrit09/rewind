use std::cell::RefCell;

use rsmpeg::avcodec::AVCodecContext;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use super::PictureError;
use crate::codec::{DecodeOn, decoder};
use crate::source;

thread_local! {
    /// Opening the graphics card takes longer than making a whole clip's pictures, so each thread keeps its device.
    static DEVICE: RefCell<Option<AVHWDeviceContext>> = const { RefCell::new(None) };
}

pub(super) struct Video {
    index: usize,
    decoder: AVCodecContext,
    on_gpu: bool,
    quarter_turns: u8,
}

impl Video {
    pub fn open(input: &AVFormatContextInput, on_gpu: bool) -> Result<Self, PictureError> {
        let (index, stream) = input
            .streams()
            .iter()
            .enumerate()
            .find(|(_, stream)| stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO)
            .ok_or(PictureError::NoVideo)?;
        let device = on_gpu.then(device).transpose()?;
        // More threads only decode frames ahead that are thrown away after the next seek.
        let on = device.as_ref().map_or(DecodeOn::Processor(c"1"), |device| {
            DecodeOn::Device(device, 0)
        });
        let decoder = decoder(&stream.codecpar(), stream.time_base, on)?;
        Ok(Self {
            index,
            decoder,
            on_gpu,
            quarter_turns: source::quarter_turns(stream),
        })
    }

    pub fn quarter_turns(&self) -> u8 {
        self.quarter_turns
    }

    pub fn on_gpu(&self) -> bool {
        self.on_gpu
    }

    /// The first frame that decodes from the keyframe at or before `at_us`, in memory.
    pub fn frame_at(
        &mut self,
        input: &mut AVFormatContextInput,
        at_us: i64,
    ) -> Result<Option<AVFrame>, PictureError> {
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

    fn in_memory(&self, frame: AVFrame) -> Result<AVFrame, PictureError> {
        if frame.hw_frames_ctx.is_null() {
            if self.on_gpu {
                return Err(PictureError::Missing("decoding on the graphics card"));
            }
            return Ok(frame);
        }
        let mut copy = AVFrame::new();
        copy.hwframe_transfer_data(&frame)?;
        // The transfer leaves out how the colors are stored.
        unsafe {
            let raw = copy.as_mut_ptr();
            (*raw).colorspace = frame.colorspace;
            (*raw).color_range = frame.color_range;
            (*raw).color_trc = frame.color_trc;
        }
        Ok(copy)
    }
}

fn device() -> Result<AVHWDeviceContext, PictureError> {
    DEVICE.with_borrow_mut(|device| {
        if let Some(device) = device {
            return Ok(device.clone());
        }
        let created = AVHWDeviceContext::create(ffi::AV_HWDEVICE_TYPE_D3D11VA, None, None, 0)?;
        Ok(device.insert(created).clone())
    })
}
