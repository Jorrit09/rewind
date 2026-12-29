use std::io;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rewind_core::platform::{AudioDevice, AudioFeed, AudioOutput, AudioSourceKind};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioClock, IAudioRenderClient,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::core::w;

use super::AudioError;
use super::client::{FORMAT, STREAM_FLAGS, wave_format};
use super::devices;
use super::stream::{RETRY, Wait, wait};
use super::watch::DefaultWatch;
use crate::com::Apartment;
use crate::event::OwnedEvent;

/// Long enough to never run dry, short enough that pausing is heard at once.
const BUFFER_TICKS: i64 = 400_000;
/// A device that asks for nothing this long has stopped without saying so.
const SILENT_DEVICE: Duration = Duration::from_secs(2);

struct Signals {
    stop: OwnedEvent,
    wake: OwnedEvent,
}

/// Plays a feed on the default speakers and follows when those change. The device is only in
/// use while the feed has something to play.
pub struct WasapiPlayback {
    signals: Arc<Signals>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiPlayback {
    pub fn start(feed: Box<dyn AudioFeed>) -> io::Result<Self> {
        let signals = Arc::new(Signals {
            stop: OwnedEvent::new(true)?,
            wake: OwnedEvent::new(false)?,
        });
        let thread = thread::Builder::new()
            .name("audio-playback".to_owned())
            .spawn({
                let signals = signals.clone();
                move || run(feed, &signals)
            })?;
        Ok(Self {
            signals,
            thread: Some(thread),
        })
    }
}

impl AudioOutput for WasapiPlayback {
    fn wake(&self) {
        self.signals.wake.set();
    }
}

impl Drop for WasapiPlayback {
    fn drop(&mut self) {
        self.signals.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(mut feed: Box<dyn AudioFeed>, signals: &Signals) {
    let _apartment = match Apartment::multi_threaded() {
        Ok(apartment) => apartment,
        Err(error) => {
            tracing::warn!("no sound: {error}");
            return;
        }
    };
    let mut task = 0;
    let priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    while !matches!(
        wait(
            &[signals.stop.handle(), signals.wake.handle()],
            Duration::MAX
        ),
        Wait::Signaled(0) | Wait::Failed
    ) {
        if let Ending::Stopped = play(feed.as_mut(), signals) {
            break;
        }
    }
    if let Ok(priority) = priority {
        let _ = unsafe { AvRevertMmThreadCharacteristics(priority) };
    }
}

enum Ending {
    Stopped,
    /// The feed has nothing to play for now.
    Idle,
}

/// Plays until the feed is out of sound, on another device when the default one changes.
fn play(feed: &mut dyn AudioFeed, signals: &Signals) -> Ending {
    loop {
        match play_on_default(feed, signals) {
            Ok(Some(ending)) => return ending,
            Ok(None) => {}
            Err(error) => {
                tracing::debug!("no sound for now: {error}");
                if let Wait::Signaled(_) = wait(&[signals.stop.handle()], RETRY) {
                    return Ending::Stopped;
                }
                if !feed.fill(&mut [], Duration::ZERO) {
                    return Ending::Idle;
                }
            }
        }
    }
}

/// `None` when the default device changed.
fn play_on_default(
    feed: &mut dyn AudioFeed,
    signals: &Signals,
) -> Result<Option<Ending>, AudioError> {
    let kind = AudioSourceKind::SystemOutput;
    let enumerator = devices::enumerator()?;
    let changed = Arc::new(OwnedEvent::new(false)?);
    let _watch = DefaultWatch::start(&enumerator, devices::flow(kind), changed.clone())?;
    let (device, _) = devices::resolve(&enumerator, kind, &AudioDevice::Default)?;
    let mut speakers = Speakers::open(unsafe { device.Activate(CLSCTX_ALL, None) }?)?;
    speakers.fill(feed)?;
    speakers.start()?;
    let handles = [
        signals.stop.handle(),
        changed.handle(),
        speakers.ready.handle(),
    ];
    loop {
        match wait(&handles, SILENT_DEVICE) {
            Wait::Signaled(0) | Wait::Failed => return Ok(Some(Ending::Stopped)),
            Wait::Signaled(1) | Wait::Timeout => return Ok(None),
            Wait::Signaled(_) => {
                if !speakers.fill(feed)? {
                    return Ok(Some(Ending::Idle));
                }
            }
        }
    }
}

struct Speakers {
    audio: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    ready: OwnedEvent,
    size: u32,
    written: u64,
}

impl Speakers {
    fn open(audio: IAudioClient) -> windows::core::Result<Self> {
        let ready = OwnedEvent::new(false)?;
        unsafe {
            audio.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                STREAM_FLAGS,
                BUFFER_TICKS,
                0,
                &wave_format(),
                None,
            )?;
            audio.SetEventHandle(ready.handle())?;
            Ok(Self {
                render: audio.GetService()?,
                clock: audio.GetService()?,
                size: audio.GetBufferSize()?,
                audio,
                ready,
                written: 0,
            })
        }
    }

    fn start(&self) -> windows::core::Result<()> {
        unsafe { self.audio.Start() }
    }

    /// Fills up the buffer; false when the feed has nothing more to play.
    fn fill(&mut self, feed: &mut dyn AudioFeed) -> windows::core::Result<bool> {
        let queued = unsafe { self.audio.GetCurrentPadding() }?;
        let room = self.size.saturating_sub(queued);
        if room == 0 {
            return Ok(true);
        }
        let audible_in = self.audible_in(queued);
        let data = unsafe { self.render.GetBuffer(room) }?;
        let samples = room as usize * usize::from(FORMAT.channels);
        let out = unsafe {
            std::ptr::write_bytes(data.cast::<f32>(), 0, samples);
            std::slice::from_raw_parts_mut(data.cast::<f32>(), samples)
        };
        let plays = feed.fill(out, audible_in);
        unsafe { self.render.ReleaseBuffer(room, 0) }?;
        self.written += u64::from(room);
        Ok(plays)
    }

    /// How long until the next sample that is written comes out of the speakers.
    fn audible_in(&self, queued: u32) -> Duration {
        let (mut position, mut frequency) = (0, 0);
        let played = unsafe {
            self.clock
                .GetFrequency()
                .map(|value| frequency = value)
                .and_then(|()| self.clock.GetPosition(&mut position, None))
        };
        let queued = f64::from(queued) / f64::from(FORMAT.sample_rate);
        let left = match played {
            Ok(()) if frequency > 0 => {
                self.written as f64 / f64::from(FORMAT.sample_rate)
                    - position as f64 / frequency as f64
            }
            _ => queued,
        };
        Duration::from_secs_f64(left.clamp(queued, 1.0))
    }
}

impl Drop for Speakers {
    fn drop(&mut self) {
        let _ = unsafe { self.audio.Stop() };
    }
}
