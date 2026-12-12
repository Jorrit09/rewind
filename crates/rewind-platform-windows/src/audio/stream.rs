use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

use rewind_core::platform::{AudioDevice, AudioEvent, AudioSink, AudioSourceKind};
use windows::Win32::Foundation::{E_FAIL, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::IMMDeviceEnumerator;
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

use super::AudioError;
use super::client::Client;
use super::com::Apartment;
use super::devices;
use super::watch::DefaultWatch;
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
        let stop = Arc::new(OwnedEvent::new(true)?);
        let (started, result) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("audio-capture".to_owned())
            .spawn({
                let stop = stop.clone();
                move || run(kind, device, sink, &stop, started)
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

const RETRY_MS: u32 = 1_000;

struct Endpoints {
    kind: AudioSourceKind,
    enumerator: IMMDeviceEnumerator,
    changed: Arc<OwnedEvent>,
    watch: Option<DefaultWatch>,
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
            watch,
        })
    }

    fn open(&self, device: &AudioDevice) -> Result<Client, AudioError> {
        let (endpoint, id) = devices::resolve(&self.enumerator, self.kind, device)?;
        Ok(Client::open(&endpoint, id, self.kind)?)
    }

    fn follows_default(&self) -> bool {
        self.watch.is_some()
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
            return;
        }
        match Client::open(&endpoint, id, endpoints.kind) {
            Ok(next) => {
                let _ = self.drain();
                self.client = Some(next);
                self.sink.on_event(AudioEvent::DefaultDeviceChanged);
            }
            Err(error) => tracing::warn!(%error, "could not open the default audio device"),
        }
    }
}

fn run(
    kind: AudioSourceKind,
    device: AudioDevice,
    sink: Box<dyn AudioSink>,
    stop: &OwnedEvent,
    started: SyncSender<Result<(), AudioError>>,
) {
    let _apartment = match Apartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = started.send(Err(error.into()));
            return;
        }
    };
    let setup = Endpoints::new(kind, &device)
        .and_then(|endpoints| endpoints.open(&device).map(|client| (endpoints, client)));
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
    let mut capture = Capture {
        sink,
        client: Some(client),
        scratch: Vec::new(),
    };

    loop {
        let mut handles = [stop.handle(), endpoints.changed.handle(), HANDLE::default()];
        let count = match &capture.client {
            Some(client) => {
                handles[2] = client.ready();
                3
            }
            None => 2,
        };
        let timeout = if capture.client.is_none() && endpoints.follows_default() {
            RETRY_MS
        } else {
            INFINITE
        };
        match wait(&handles[..count], timeout) {
            Wait::Signaled(0) => return,
            Wait::Signaled(1) | Wait::Timeout => capture.switch_to_default(&mut endpoints),
            Wait::Signaled(_) => {
                if let Err(error) = capture.drain() {
                    tracing::warn!(%error, "audio device stopped");
                    capture.lose();
                    if !endpoints.follows_default() {
                        return;
                    }
                }
            }
            Wait::Failed => {
                tracing::error!("waiting for audio failed");
                capture.lose();
                return;
            }
        }
    }
}

enum Wait {
    Signaled(usize),
    Timeout,
    Failed,
}

fn wait(handles: &[HANDLE], timeout: u32) -> Wait {
    let result = unsafe { WaitForMultipleObjects(handles, false, timeout) };
    if result == WAIT_TIMEOUT {
        return Wait::Timeout;
    }
    match result.0.checked_sub(WAIT_OBJECT_0.0) {
        Some(index) if (index as usize) < handles.len() => Wait::Signaled(index as usize),
        _ => Wait::Failed,
    }
}
