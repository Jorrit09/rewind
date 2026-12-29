use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rewind_core::platform::{AudioDevice, AudioEvent, AudioSink, AudioSourceKind};
use windows::Win32::Foundation::{E_FAIL, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::IMMDeviceEnumerator;
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

use super::AudioError;
use super::client::Client;
use super::devices;
use super::watch::DefaultWatch;
use crate::com::Apartment;
use crate::event::OwnedEvent;

pub(super) struct Stream {
    stop: Arc<OwnedEvent>,
    thread: Option<JoinHandle<()>>,
}

impl Stream {
    pub fn start(
        kind: AudioSourceKind,
        device: AudioDevice,
        sink: Box<dyn AudioSink>,
    ) -> Result<Self, AudioError> {
        Self::spawn(move |stop| run(kind, device, sink, stop))
    }

    /// Does not wait until sound comes in: Windows can take seconds, and video waits meanwhile.
    pub fn spawn(run: impl FnOnce(&OwnedEvent) + Send + 'static) -> Result<Self, AudioError> {
        let stop = Arc::new(OwnedEvent::new(true)?);
        let thread = std::thread::Builder::new()
            .name("audio-capture".to_owned())
            .spawn({
                let stop = stop.clone();
                move || run(&stop)
            })
            .map_err(|e| windows::core::Error::new(E_FAIL, e.to_string()))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) const RETRY: Duration = Duration::from_secs(1);
/// Windows hands over sound every 10 ms and keeps 200 ms of it. Taking a few pieces at once wakes
/// the processor less often.
const GATHER: Duration = Duration::from_millis(30);
/// A device can stop without a sign, such as when its sample rate changes.
const CHECK_SILENT: Duration = Duration::from_secs(2);

struct Endpoints {
    kind: AudioSourceKind,
    enumerator: IMMDeviceEnumerator,
    changed: Arc<OwnedEvent>,
    _watch: Option<DefaultWatch>,
}

impl Endpoints {
    fn new(kind: AudioSourceKind, device: &AudioDevice) -> Result<Self, AudioError> {
        let enumerator = devices::enumerator()?;
        let changed = Arc::new(OwnedEvent::new(false)?);
        let watch = match device {
            AudioDevice::Default => Some(DefaultWatch::start(
                &enumerator,
                devices::flow(kind),
                changed.clone(),
            )?),
            AudioDevice::Id(_) => None,
        };
        Ok(Self {
            kind,
            enumerator,
            changed,
            _watch: watch,
        })
    }

    fn open(&self, device: &AudioDevice) -> Result<Client, AudioError> {
        let (endpoint, id) = devices::resolve(&self.enumerator, self.kind, device)?;
        Ok(Client::open(&endpoint, id, self.kind)?)
    }

    fn refresh(&mut self) {
        match Self::new(self.kind, &AudioDevice::Default) {
            Ok(fresh) => *self = fresh,
            Err(error) => tracing::debug!(%error, "audio devices still unavailable"),
        }
    }
}

struct Capture {
    sink: Box<dyn AudioSink>,
    client: Option<Client>,
    scratch: Vec<f32>,
    switch_pending: bool,
}

impl Capture {
    fn drain(&mut self) -> windows::core::Result<bool> {
        match &mut self.client {
            Some(client) => client.drain(&mut self.scratch, self.sink.as_mut()),
            None => Ok(false),
        }
    }

    fn lose(&mut self) {
        if self.client.take().is_some() {
            self.sink.on_event(AudioEvent::DeviceLost);
        }
    }

    fn reconnect(&mut self, endpoints: &mut Endpoints, device: &AudioDevice) {
        if matches!(device, AudioDevice::Default) {
            self.switch_to_default(endpoints);
            return;
        }
        if self.client.is_some() {
            return;
        }
        match endpoints.open(device) {
            Ok(client) => {
                self.client = Some(client);
                self.sink.on_event(AudioEvent::DeviceChanged);
            }
            Err(error) => tracing::debug!(%error, "chosen audio device still unavailable"),
        }
    }

    fn switch_to_default(&mut self, endpoints: &mut Endpoints) {
        let (endpoint, id) =
            match devices::resolve(&endpoints.enumerator, endpoints.kind, &AudioDevice::Default) {
                Ok(found) => found,
                Err(error) => {
                    tracing::debug!(%error, "no default audio device");
                    if self.client.is_none() && !matches!(error, AudioError::NoDefaultDevice) {
                        endpoints.refresh();
                    }
                    return;
                }
            };
        if self.client.as_ref().map(Client::id) == Some(id.as_str()) {
            self.switch_pending = false;
            return;
        }
        match Client::open(&endpoint, id, endpoints.kind) {
            Ok(next) => {
                let _ = self.drain();
                self.client = Some(next);
                self.switch_pending = false;
                self.sink.on_event(AudioEvent::DeviceChanged);
            }
            Err(error) => {
                if self.switch_pending {
                    tracing::debug!(%error, "the new default audio device is still not ready");
                } else {
                    tracing::warn!(%error, "the new default audio device is not ready, retrying");
                }
                self.switch_pending = true;
                endpoints.refresh();
            }
        }
    }
}

fn run(kind: AudioSourceKind, device: AudioDevice, sink: Box<dyn AudioSink>, stop: &OwnedEvent) {
    let _apartment = match Apartment::multi_threaded() {
        Ok(apartment) => apartment,
        Err(error) => {
            tracing::warn!(?kind, "recording without this sound: {error}");
            return;
        }
    };
    let Some(mut endpoints) = wait_for_audio(kind, &device, stop) else {
        return;
    };
    let client = endpoints
        .open(&device)
        .inspect_err(|error| tracing::warn!(?kind, "no sound yet, trying again: {error}"))
        .ok();
    let mut capture = Capture {
        sink,
        client,
        scratch: Vec::new(),
        switch_pending: false,
    };

    let mut next_retry = Instant::now() + RETRY;
    let mut gather = Gather::default();
    loop {
        let mut handles = [stop.handle(), endpoints.changed.handle(), HANDLE::default()];
        let count = match &capture.client {
            Some(client) if !gather.resting() => {
                handles[2] = client.ready();
                3
            }
            _ => 2,
        };
        let retrying = capture.client.is_none() || capture.switch_pending;
        let mut timeout = gather.timeout();
        if retrying {
            timeout = timeout.min(next_retry.saturating_duration_since(Instant::now()));
        }
        match wait(&handles[..count], timeout) {
            Wait::Signaled(0) => return,
            Wait::Signaled(1) => {
                capture.reconnect(&mut endpoints, &device);
                next_retry = Instant::now() + RETRY;
            }
            Wait::Timeout | Wait::Signaled(_) => {
                let any = capture.drain().unwrap_or_else(|error| {
                    tracing::warn!(%error, "audio device stopped");
                    capture.lose();
                    false
                });
                gather.rest_if(any);
            }
            Wait::Failed => {
                tracing::error!("waiting for audio failed");
                capture.lose();
                return;
            }
        }
        if (capture.client.is_none() || capture.switch_pending) && Instant::now() >= next_retry {
            capture.reconnect(&mut endpoints, &device);
            next_retry = Instant::now() + RETRY;
        }
    }
}

/// The audio service can still be starting when the user signs in. None when told to stop.
fn wait_for_audio(
    kind: AudioSourceKind,
    device: &AudioDevice,
    stop: &OwnedEvent,
) -> Option<Endpoints> {
    let mut warned = false;
    loop {
        match Endpoints::new(kind, device) {
            Ok(endpoints) => return Some(endpoints),
            Err(error) if !warned => {
                tracing::warn!(?kind, "Windows has no sound yet, trying again: {error}");
                warned = true;
            }
            Err(_) => {}
        }
        if !matches!(wait(&[stop.handle()], RETRY), Wait::Timeout) {
            return None;
        }
    }
}

/// Lets sound pile up for a moment after it was taken.
#[derive(Default)]
pub(super) struct Gather {
    until: Option<Instant>,
}

impl Gather {
    pub fn resting(&self) -> bool {
        self.until.is_some()
    }

    pub fn timeout(&self) -> Duration {
        self.until.map_or(CHECK_SILENT, |until| {
            until.saturating_duration_since(Instant::now())
        })
    }

    /// Without sound, Windows says when there is some again.
    pub fn rest_if(&mut self, any: bool) {
        self.until = any.then(|| Instant::now() + GATHER);
    }
}

pub(super) enum Wait {
    Signaled(usize),
    Timeout,
    Failed,
}

pub(super) fn wait(handles: &[HANDLE], timeout: Duration) -> Wait {
    let timeout = u32::try_from(timeout.as_millis()).unwrap_or(INFINITE - 1);
    let result = unsafe { WaitForMultipleObjects(handles, false, timeout) };
    if result == WAIT_TIMEOUT {
        return Wait::Timeout;
    }
    match result.0.checked_sub(WAIT_OBJECT_0.0) {
        Some(index) if (index as usize) < handles.len() => Wait::Signaled(index as usize),
        _ => Wait::Failed,
    }
}
