use std::collections::VecDeque;
use std::time::Duration;

use super::PushError;
use super::packet::{Packet, Payload};
use crate::time::Timestamp;

#[derive(Debug)]
pub(super) struct Track<D> {
    packets: VecDeque<Packet<D>>,
    bytes: usize,
    first_index: u64,
    keyframes: VecDeque<u64>,
    groups: bool,
}

impl<D: Payload> Track<D> {
    pub fn video() -> Self {
        Self::new(true)
    }

    pub fn audio() -> Self {
        Self::new(false)
    }

    fn new(groups: bool) -> Self {
        Self {
            packets: VecDeque::new(),
            bytes: 0,
            first_index: 0,
            keyframes: VecDeque::new(),
            groups,
        }
    }

    pub fn push(&mut self, packet: Packet<D>) -> Result<(), PushError> {
        if self.last().is_some_and(|last| packet.dts <= last.dts) {
            return Err(PushError::OutOfOrder);
        }
        if self.groups && packet.keyframe {
            self.keyframes
                .push_back(self.first_index + self.packets.len() as u64);
        }
        self.bytes += packet.data.byte_len();
        self.packets.push_back(packet);
        Ok(())
    }

    pub fn front(&self) -> Option<&Packet<D>> {
        self.packets.front()
    }

    pub fn last(&self) -> Option<&Packet<D>> {
        self.packets.back()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn group_count(&self) -> usize {
        self.keyframes.len()
    }

    pub fn span(&self) -> Duration {
        match (self.front(), self.last()) {
            (Some(first), Some(last)) => last.dts.duration_since(first.dts),
            _ => Duration::ZERO,
        }
    }

    pub fn packets(&self) -> impl Iterator<Item = &Packet<D>> {
        self.packets.iter()
    }

    pub fn clear(&mut self) {
        *self = Self::new(self.groups);
    }

    pub fn drop_groups_before(&mut self, cutoff: Timestamp) {
        debug_assert!(self.groups);
        while let Some(&next) = self.keyframes.get(1) {
            let offset = (next - self.first_index) as usize;
            if self.packets[offset].dts > cutoff {
                break;
            }
            for _ in 0..offset {
                self.pop_front();
            }
            self.keyframes.pop_front();
        }
    }

    pub fn drop_ended_by(&mut self, limit: Timestamp) {
        debug_assert!(!self.groups);
        while self.front().is_some_and(|p| p.end() <= limit) {
            self.pop_front();
        }
    }

    fn pop_front(&mut self) {
        if let Some(packet) = self.packets.pop_front() {
            self.bytes -= packet.data.byte_len();
            self.first_index += 1;
        }
    }
}
