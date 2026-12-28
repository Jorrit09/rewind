use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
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

pub(super) type Started = SyncSender<Result<(), AudioError>>;

impl Stream {
    pub fn start(
        kind: AudioSourceKind,
        device: AudioDevice,
        sink: Box<dyn AudioSink>,
    ) -> Result<Self, AudioError> {
        Self::spawn(move |stop, started| run(kind, device, sink, stop, started))
    }

    pub fn spawn(
        run: impl FnOnce(&OwnedEvent, Started) + Send + 'static,
    ) -> Result<Self, AudioError> {
        let stop = Arc::new(OwnedEvent::new(true)?);
        let (started, result) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("audio-capture".to_owned())
            .spawn({
                let stop = stop.clone();
                move || run(&stop, started)
            })
            .map_err(|e| windows::core::Error::new(E_FAIL, e.to_string()))?;
        match result.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(windows::core::Error::from(E_FAIL).into())
            }
        }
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
    fn drain(&mut self) -> windows::core::Result<()> {
        match &mut self.client {
            Some(client) => client.drain(&mut self.scratch, self.sink.as_mut()),
            None => Ok(()),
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

fn run(
    kind: AudioSourceKind,
    device: AudioDevice,
    sink: Box<dyn AudioSink>,
    stop: &OwnedEvent,
    started: Started,
) {
    let _apartment = match Apartment::multi_threaded() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = started.send(Err(error.into()));
            return;
        }
    };
    let setup = Endpoints::new(kind, &device).and_then(|endpoints| {
        let client = match endpoints.open(&device) {
            Ok(client) => Some(client),
            Err(AudioError::NoDefaultDevice | AudioError::DeviceUnavailable(_)) => None,
            Err(error) => return Err(error),
        };
        Ok((endpoints, client))
    });
    let (mut endpoints, client) = match setup {
        Ok(setup) => {
            let _ = started.send(Ok(()));
            setup
        }
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    if client.is_none() {
        tracing::info!(?kind, "no audio device yet, waiting for one");
    }
    let mut capture = Capture {
        sink,
        client,
        scratch: Vec::new(),
        switch_pending: false,
    };

    let mut next_retry = Instant::now() + RETRY;
    loop {
        let mut handles = [stop.handle(), endpoints.changed.handle(), HANDLE::default()];
        let count = match &capture.client {
            Some(client) => {
                handles[2] = client.ready();
                3
            }
            None => 2,
        };
        let retrying = capture.client.is_none() || capture.switch_pending;
        let timeout = if retrying {
            let left = next_retry.saturating_duration_since(Instant::now());
            u32::try_from(left.as_millis()).unwrap_or(INFINITE - 1)
        } else {
            INFINITE
        };
        match wait(&handles[..count], timeout) {
            Wait::Signaled(0) => return,
            Wait::Signaled(1) => {
                capture.reconnect(&mut endpoints, &device);
                next_retry = Instant::now() + RETRY;
            }
            Wait::Timeout => {}
            Wait::Signaled(_) => {
                if let Err(error) = capture.drain() {
                    tracing::warn!(%error, "audio device stopped");
                    capture.lose();
                }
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

pub(super) enum Wait {
    Signaled(usize),
    Timeout,
    Failed,
}

pub(super) fn wait(handles: &[HANDLE], timeout: u32) -> Wait {
    let result = unsafe { WaitForMultipleObjects(handles, false, timeout) };
    if result == WAIT_TIMEOUT {
        return Wait::Timeout;
    }
    match result.0.checked_sub(WAIT_OBJECT_0.0) {
        Some(index) if (index as usize) < handles.len() => Wait::Signaled(index as usize),
        _ => Wait::Failed,
    }
}
