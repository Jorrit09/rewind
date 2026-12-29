use std::ptr;

use rewind_core::audio::AudioFormat;
use rewind_core::platform::{AudioChunk, AudioEvent, AudioSink, AudioSourceKind, ProgramSound};
use rewind_core::time::Timestamp;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient, IMMDevice, WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::Result;

use super::program;
use crate::event::OwnedEvent;

pub(super) const FORMAT: AudioFormat = AudioFormat::STANDARD;
/// Windows converts between the device's own format and [`FORMAT`].
pub(super) const STREAM_FLAGS: u32 = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
const BUFFER_TICKS: i64 = 2_000_000;

pub(super) fn wave_format() -> WAVEFORMATEX {
    let block = FORMAT.channels * 4;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: FORMAT.channels,
        nSamplesPerSec: FORMAT.sample_rate,
        nAvgBytesPerSec: FORMAT.sample_rate * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

pub(super) struct Client {
    id: String,
    audio: IAudioClient,
    capture: IAudioCaptureClient,
    ready: OwnedEvent,
    fresh: bool,
    expected: Option<Timestamp>,
}

impl Client {
    pub fn open(device: &IMMDevice, id: String, kind: AudioSourceKind) -> Result<Self> {
        let audio: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
        let mut flags = STREAM_FLAGS;
        if kind == AudioSourceKind::SystemOutput {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        Self::start(audio, flags, id)
    }

    pub fn open_program(sound: ProgramSound, stop: &OwnedEvent) -> Result<Self> {
        let audio = program::activate(sound, stop)?;
        Self::start(
            audio,
            STREAM_FLAGS | AUDCLNT_STREAMFLAGS_LOOPBACK,
            String::new(),
        )
    }

    fn start(audio: IAudioClient, flags: u32, id: String) -> Result<Self> {
        unsafe {
            audio.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_TICKS,
                0,
                &wave_format(),
                None,
            )
        }?;
        let ready = OwnedEvent::new(false)?;
        unsafe { audio.SetEventHandle(ready.handle()) }?;
        let capture: IAudioCaptureClient = unsafe { audio.GetService() }?;
        unsafe { audio.Start() }?;
        Ok(Self {
            id,
            audio,
            capture,
            ready,
            fresh: true,
            expected: None,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn ready(&self) -> HANDLE {
        self.ready.handle()
    }

    /// Hands over all sound there is, and says whether there was any.
    pub fn drain(&mut self, scratch: &mut Vec<f32>, sink: &mut dyn AudioSink) -> Result<bool> {
        let mut any = false;
        let channels = usize::from(FORMAT.channels);
        while unsafe { self.capture.GetNextPacketSize() }? > 0 {
            let mut data = ptr::null_mut();
            let mut frames = 0;
            let mut flags = 0;
            let mut qpc = 0;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
            }?;
            if frames == 0 {
                let _ = unsafe { self.capture.ReleaseBuffer(0) };
                break;
            }
            any = true;
            let len = frames as usize * channels;
            scratch.clear();
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                scratch.resize(len, 0.0);
            } else {
                scratch.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast(), len) });
            }
            unsafe { self.capture.ReleaseBuffer(frames) }?;

            let timestamp = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 {
                Timestamp::from_ticks(qpc)
            } else if let Some(expected) = self.expected {
                expected
            } else {
                continue;
            };
            self.expected =
                Some(timestamp.saturating_add(FORMAT.frames_to_duration(frames.into())));
            let discontinuity =
                self.fresh || flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            self.fresh = false;
            sink.on_event(AudioEvent::Chunk(AudioChunk {
                samples: scratch,
                channels: FORMAT.channels,
                sample_rate: FORMAT.sample_rate,
                timestamp,
                discontinuity,
            }));
        }
        Ok(any)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = unsafe { self.audio.Stop() };
    }
}
