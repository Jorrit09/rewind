mod client;
mod devices;
mod playback;
mod program;
mod stream;
mod watch;

use rewind_core::platform::{
    AudioDevice, AudioDeviceInfo, AudioSink, AudioSource, AudioSourceKind, ProgramSound,
};

pub use playback::WasapiPlayback;
use stream::Stream;

use crate::com::Apartment;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("audio device {0} was not found")]
    DeviceNotFound(String),
    #[error("audio device {0} is unplugged or turned off")]
    DeviceUnavailable(String),
    #[error("no default audio device")]
    NoDefaultDevice,
    #[error("audio capture is already running")]
    AlreadyRunning,
    #[error("audio capture failed: {0}")]
    Platform(#[from] windows::core::Error),
}

#[derive(Default)]
pub struct WasapiAudio {
    stream: Option<Stream>,
}

impl WasapiAudio {
    pub fn is_running(&self) -> bool {
        self.stream.as_ref().is_some_and(Stream::is_running)
    }

    fn make_room(&mut self) -> Result<(), AudioError> {
        if self.is_running() {
            return Err(AudioError::AlreadyRunning);
        }
        self.stream = None;
        Ok(())
    }
}

impl AudioSource for WasapiAudio {
    type Error = AudioError;

    fn devices(&self, kind: AudioSourceKind) -> Result<Vec<AudioDeviceInfo>, Self::Error> {
        let _com = Apartment::multi_threaded()?;
        devices::list(&devices::enumerator()?, kind)
    }

    fn start(
        &mut self,
        kind: AudioSourceKind,
        device: &AudioDevice,
        sink: Box<dyn AudioSink>,
    ) -> Result<(), Self::Error> {
        self.make_room()?;
        self.stream = Some(Stream::start(kind, device.clone(), sink)?);
        Ok(())
    }

    fn start_program(
        &mut self,
        sound: ProgramSound,
        sink: Box<dyn AudioSink>,
    ) -> Result<(), Self::Error> {
        self.make_room()?;
        self.stream = Some(Stream::spawn(move |stop, started| {
            program::run(sound, sink, stop, started);
        })?);
        Ok(())
    }

    fn stop(&mut self) {
        self.stream = None;
    }
}
