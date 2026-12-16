use std::sync::mpsc::Sender;

use rewind_core::audio::{AudioFormat, AudioStamper, MICROPHONE_TRACK};
use rewind_core::config::Config;
use rewind_core::platform::{AudioDevice, AudioEvent, AudioSource, AudioSourceKind};
use rewind_platform_windows::WasapiAudio;

use crate::pipeline::Input;

/// The microphone track; closed while recording is paused so Windows stops showing it in use.
pub struct Microphone {
    source: WasapiAudio,
    device: Option<AudioDevice>,
    inputs: Sender<Input>,
}

impl Microphone {
    pub fn new(config: &Config, inputs: Sender<Input>) -> Self {
        let device = config.microphone.then(|| {
            config
                .microphone_device
                .clone()
                .map_or(AudioDevice::Default, AudioDevice::Id)
        });
        let microphone = Self {
            source: WasapiAudio::default(),
            device,
            inputs,
        };
        if microphone.device.is_some() {
            microphone.log_devices();
        }
        microphone
    }

    pub fn start(&mut self) {
        let Some(device) = &self.device else {
            return;
        };
        let sink = sink(self.inputs.clone(), MICROPHONE_TRACK);
        if let Err(error) = self
            .source
            .start(AudioSourceKind::Microphone, device, Box::new(sink))
        {
            tracing::warn!("recording without the microphone: {error}");
        }
    }

    pub fn stop(&mut self) {
        self.source.stop();
    }

    fn log_devices(&self) {
        match self.source.devices(AudioSourceKind::Microphone) {
            Ok(devices) if devices.is_empty() => tracing::info!("no microphone connected"),
            Ok(devices) => {
                for device in devices {
                    tracing::info!(name = %device.name, id = %device.id, default = device.is_default, "microphone");
                }
            }
            Err(error) => tracing::warn!("cannot list microphones: {error}"),
        }
    }
}

pub fn sink(inputs: Sender<Input>, track: usize) -> impl FnMut(AudioEvent<'_>) + Send {
    let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
    let source = if track == MICROPHONE_TRACK {
        "microphone"
    } else {
        "audio output"
    };
    move |event| match event {
        AudioEvent::Chunk(chunk) => match stamper.stamp(&chunk) {
            Ok(Some(packet)) => {
                let _ = inputs.send(Input::Audio(track, packet));
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(source, "audio chunk dropped: {error}"),
        },
        AudioEvent::DeviceChanged => {
            tracing::info!(source, "audio device connected");
            stamper.resync();
        }
        AudioEvent::DeviceLost => {
            tracing::warn!(source, "audio device lost, waiting for it to come back");
            stamper.resync();
        }
    }
}
