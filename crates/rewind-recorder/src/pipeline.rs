use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use rewind_core::audio::AudioFormat;
use rewind_core::buffer::{AudioPacket, ReplayBuffer, VideoPacket};
use rewind_core::games::{FocusHistory, Game};
use rewind_core::naming::clip_place;
use rewind_core::platform::{GpuSurface, GpuVendor};
use rewind_core::time::Timestamp;
use rewind_media::{EncoderSettings, SaveRequest, Saver, VideoEncoder, VideoFormat, open_encoder};
use rewind_platform_windows::{GpuFrame, local_time, now};

use crate::stats::Stats;

const RETRY_AFTER: Duration = Duration::from_secs(3);

pub enum Input {
    Frame(GpuFrame, Timestamp),
    Resized,
    Audio(AudioPacket),
    Save,
    Focus(Option<Game>, Timestamp),
    Stop(Option<String>),
}

pub struct Settings {
    pub vendor: GpuVendor,
    pub encoder: EncoderSettings,
    pub window: Duration,
    pub output_dir: PathBuf,
}

pub fn run(inputs: &Receiver<Input>, settings: &Settings, saver: &Saver) -> Option<String> {
    let mut pipeline = Pipeline {
        settings,
        buffer: ReplayBuffer::new(settings.window, 1),
        encoder: None,
        retry_at: None,
        packets: Vec::new(),
        stats: Stats::new(),
        focus: FocusHistory::new(settings.window),
    };
    for input in inputs {
        match input {
            Input::Frame(frame, time) => pipeline.encode(frame, time),
            Input::Resized => pipeline.close_encoder(),
            Input::Audio(packet) => pipeline.push_audio(packet),
            Input::Save => pipeline.save(saver),
            Input::Focus(game, at) => pipeline.focus.focus(game, at),
            Input::Stop(reason) => return reason,
        }
        pipeline.stats.report_if_due(pipeline.buffer.memory_bytes());
    }
    None
}

struct Pipeline<'a> {
    settings: &'a Settings,
    buffer: ReplayBuffer<Arc<VideoFormat>>,
    encoder: Option<Box<dyn VideoEncoder>>,
    retry_at: Option<Timestamp>,
    packets: Vec<VideoPacket>,
    stats: Stats,
    focus: FocusHistory,
}

impl Pipeline<'_> {
    fn encode(&mut self, frame: GpuFrame, time: Timestamp) {
        let size = (frame.width(), frame.height());
        if self
            .encoder
            .as_ref()
            .is_some_and(|e| (e.format().width, e.format().height) != size)
        {
            self.close_encoder();
        }
        self.ensure_encoder(&frame, time);
        let Some(encoder) = self.encoder.as_mut() else {
            return;
        };
        let started = Instant::now();
        let encoded = encoder.encode(Box::new(frame), time, &mut self.packets);
        self.stats.frame(started.elapsed());
        if let Err(error) = encoded {
            tracing::error!("encoding failed, restarting the encoder: {error}");
            self.fail(time);
        }
        self.flush_packets();
    }

    fn ensure_encoder(&mut self, frame: &GpuFrame, time: Timestamp) {
        if self.encoder.is_some() || self.retry_at.is_some_and(|at| time < at) {
            return;
        }
        match open_encoder(self.settings.vendor, frame, self.settings.encoder) {
            Ok(encoder) => {
                self.buffer.start_segment(encoder.format().clone());
                self.encoder = Some(encoder);
                self.retry_at = None;
            }
            Err(error) => {
                tracing::error!("cannot start the encoder: {error}");
                self.fail(time);
            }
        }
    }

    fn fail(&mut self, time: Timestamp) {
        self.encoder = None;
        self.buffer.clear();
        self.retry_at = Some(time.saturating_add(RETRY_AFTER));
    }

    fn close_encoder(&mut self) {
        if let Some(mut encoder) = self.encoder.take()
            && let Err(error) = encoder.finish(&mut self.packets)
        {
            tracing::warn!("cannot finish the encoder: {error}");
        }
        self.flush_packets();
        self.retry_at = None;
    }

    fn flush_packets(&mut self) {
        for packet in self.packets.drain(..) {
            if let Err(error) = self.buffer.push_video(packet) {
                tracing::debug!("video packet dropped: {error}");
            }
        }
    }

    fn push_audio(&mut self, packet: AudioPacket) {
        if let Err(error) = self.buffer.push_audio(0, packet) {
            tracing::debug!("audio packet dropped: {error}");
        }
    }

    fn save(&self, saver: &Saver) {
        let Some(clip) = self.buffer.snapshot() else {
            tracing::warn!("nothing recorded yet, no clip saved");
            return;
        };
        let game = clip
            .start()
            .and_then(|start| self.focus.main_game(start, now()))
            .map(|g| g.name.as_str());
        let (folder, stem) = clip_place(game, local_time());
        tracing::info!(
            seconds = clip.duration().as_secs_f32(),
            game = game.unwrap_or_default(),
            "saving clip"
        );
        saver.save(
            SaveRequest {
                clip,
                audio_format: AudioFormat::STANDARD,
                dir: self.settings.output_dir.join(folder),
                stem,
            },
            Box::new(|result| match result {
                Ok(path) => tracing::info!(path = %path.display(), "clip saved"),
                Err(error) => tracing::error!("{error}"),
            }),
        );
    }
}
