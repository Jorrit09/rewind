use std::sync::mpsc::Sender;
use std::time::Duration;

use rewind_core::audio::{AudioFormat, AudioStamper, GAME_TRACK, MICROPHONE_TRACK, OTHER_TRACK};
use rewind_core::config::Config;
use rewind_core::games::{FocusedGame, GameSource};
use rewind_core::platform::{
    AudioDevice, AudioEvent, AudioSource, AudioSourceKind, ProcessId, ProgramSound, WindowId,
};
use rewind_core::time::Timestamp;
use rewind_platform_windows::{WasapiAudio, now, window_exists};

use crate::pipeline::Input;

const MOST_AHEAD: Duration = Duration::from_secs(1);

/// What is recorded besides the sound of the speakers.
pub struct Sounds {
    pub game: GameSound,
    microphone: Microphone,
}

impl Sounds {
    pub fn new(config: &Config, inputs: &Sender<Input>) -> Self {
        Self {
            game: GameSound::new(inputs.clone()),
            microphone: Microphone::new(config, inputs.clone()),
        }
    }

    pub fn start(&mut self) {
        self.microphone.start();
        self.game.start();
    }

    pub fn stop(&mut self) {
        self.microphone.stop();
        self.game.stop();
    }
}

/// The microphone track; closed while recording is paused so Windows stops showing it in use.
struct Microphone {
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

/// The sound of the open game apart from everything else that plays.
pub struct GameSound {
    game: WasapiAudio,
    other: WasapiAudio,
    open: Option<(ProcessId, WindowId)>,
    inputs: Sender<Input>,
}

impl GameSound {
    pub fn new(inputs: Sender<Input>) -> Self {
        Self {
            game: WasapiAudio::default(),
            other: WasapiAudio::default(),
            open: None,
            inputs,
        }
    }

    /// Remembers the game; `start` records it.
    pub fn follow(&mut self, focused: &FocusedGame) {
        if !replaces(self.open, focused, window_exists) {
            return;
        }
        let same = self.open.is_some_and(|(open, _)| open == focused.process);
        self.open = Some((focused.process, focused.window));
        if !same {
            self.stop();
        }
    }

    pub fn start(&mut self) {
        let Some((process, _)) = self.open else {
            return;
        };
        if self.game.is_running() && self.other.is_running() {
            return;
        }
        self.stop();
        let started = self
            .game
            .start_program(
                ProgramSound::Only(process),
                Box::new(sink(self.inputs.clone(), GAME_TRACK)),
            )
            .and_then(|()| {
                self.other.start_program(
                    ProgramSound::AllExcept(process),
                    Box::new(sink(self.inputs.clone(), OTHER_TRACK)),
                )
            });
        if let Err(error) = started {
            tracing::warn!("cannot record the game apart from other sound: {error}");
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        self.game.stop();
        self.other.stop();
    }

    pub fn stop_when_closed(&mut self) {
        if self
            .open
            .take_if(|(_, window)| !window_exists(*window))
            .is_some()
        {
            self.stop();
        }
    }
}

/// A program that is only a game because it fills the screen does not replace an open game.
fn replaces(
    open: Option<(ProcessId, WindowId)>,
    focused: &FocusedGame,
    exists: impl Fn(WindowId) -> bool,
) -> bool {
    open.is_none_or(|(process, window)| {
        process == focused.process
            || focused.game.source != GameSource::Fullscreen
            || !exists(window)
    })
}

pub fn sink(inputs: Sender<Input>, track: usize) -> impl FnMut(AudioEvent<'_>) + Send {
    let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
    let source = match track {
        MICROPHONE_TRACK => "microphone",
        GAME_TRACK => "game",
        OTHER_TRACK => "other sound",
        _ => "audio output",
    };
    let mut ahead = false;
    move |event| match event {
        AudioEvent::Chunk(chunk) if is_ahead(chunk.timestamp, now()) => {
            if !ahead {
                tracing::warn!(
                    source,
                    "sound with a time that is still to come is left out"
                );
            }
            ahead = true;
        }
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

/// The recording throws away what is much older than the newest sound, so a driver with a wrong clock
/// would erase it.
fn is_ahead(time: Timestamp, now: Timestamp) -> bool {
    time > now.saturating_add(MOST_AHEAD)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rewind_core::games::Game;
    use rewind_core::platform::AudioChunk;

    use super::*;

    fn focused(process: u32, source: GameSource) -> FocusedGame {
        FocusedGame {
            game: Game {
                name: "Game".to_owned(),
                exe: PathBuf::from("game.exe"),
                source,
            },
            monitor: None,
            runs_as_admin: false,
            window: WindowId(7),
            process: ProcessId(process),
        }
    }

    #[test]
    fn sound_from_the_future_does_not_reach_the_recording() {
        let (inputs, received) = std::sync::mpsc::channel();
        let mut sink = sink(inputs, GAME_TRACK);
        let mut send = |timestamp| {
            sink(AudioEvent::Chunk(AudioChunk {
                samples: &[0.0; 960],
                channels: 2,
                sample_rate: 48_000,
                timestamp,
                discontinuity: false,
            }));
        };
        let now = now();
        send(now);
        send(now.saturating_add(Duration::from_secs(3600)));
        send(now.saturating_add(Duration::from_millis(10)));
        let times: Vec<_> = received
            .try_iter()
            .map(|input| match input {
                Input::Audio(_, packet) => packet.pts,
                _ => panic!("not sound"),
            })
            .collect();
        assert_eq!(times, [now, now.saturating_add(Duration::from_millis(10))]);
    }

    #[test]
    fn an_open_game_keeps_its_track_when_a_program_fills_the_screen() {
        let open = Some((ProcessId(1), WindowId(5)));
        let video = focused(2, GameSource::Fullscreen);
        assert!(!replaces(open, &video, |_| true));
        assert!(replaces(open, &video, |_| false));
        assert!(replaces(None, &video, |_| true));
        assert!(replaces(open, &focused(2, GameSource::Steam), |_| true));
        assert!(replaces(open, &focused(1, GameSource::Fullscreen), |_| {
            true
        }));
    }
}
