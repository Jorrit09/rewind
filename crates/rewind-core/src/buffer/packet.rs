use std::sync::Arc;
use std::time::Duration;

use crate::time::Timestamp;

pub type VideoData = Arc<[u8]>;
pub type AudioData = Arc<[f32]>;
pub type VideoPacket = Packet<VideoData>;
pub type AudioPacket = Packet<AudioData>;

#[derive(Debug, Clone, PartialEq)]
pub struct Packet<D> {
    pub pts: Timestamp,
    pub dts: Timestamp,
    pub duration: Duration,
    pub keyframe: bool,
    pub data: D,
}

impl<D> Packet<D> {
    pub fn end(&self) -> Timestamp {
        self.pts.saturating_add(self.duration)
    }
}

impl AudioPacket {
    pub fn audio(timestamp: Timestamp, duration: Duration, samples: AudioData) -> Self {
        Self {
            pts: timestamp,
            dts: timestamp,
            duration,
            keyframe: true,
            data: samples,
        }
    }
}

pub trait Payload: Clone {
    fn byte_len(&self) -> usize;
}

impl<T> Payload for Arc<[T]> {
    fn byte_len(&self) -> usize {
        size_of_val::<[T]>(self)
    }
}
