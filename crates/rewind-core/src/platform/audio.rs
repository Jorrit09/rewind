use crate::time::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSourceKind {
    SystemOutput,
    Microphone,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AudioDevice {
    #[default]
    Default,
    Id(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct AudioChunk<'a> {
    pub samples: &'a [f32],
    pub channels: u16,
    pub sample_rate: u32,
    pub timestamp: Timestamp,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum AudioEvent<'a> {
    Chunk(AudioChunk<'a>),
    DefaultDeviceChanged,
    DeviceLost,
}

pub trait AudioSink: Send {
    fn on_event(&mut self, event: AudioEvent<'_>);
}

pub trait AudioSource {
    type Error: std::error::Error + Send + Sync + 'static;

    fn devices(&self, kind: AudioSourceKind) -> Result<Vec<AudioDeviceInfo>, Self::Error>;

    fn start(
        &mut self,
        kind: AudioSourceKind,
        device: &AudioDevice,
        sink: Box<dyn AudioSink>,
    ) -> Result<(), Self::Error>;

    fn stop(&mut self);
}
