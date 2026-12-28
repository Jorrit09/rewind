use rsmpeg::avcodec::AVPacket;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::ffi;

use super::{TrimError, header};
use crate::source;

/// Pictures this close to a cut count as being on it, in seconds.
const SLACK: f64 = 0.0005;

/// Where to cut, with all times in ticks of the video stream.
#[derive(Debug, Clone, Copy)]
pub(super) struct Plan {
    pub video: usize,
    pub time_base: ffi::AVRational,
    pub start: i64,
    /// `i64::MAX` when everything after the start stays.
    pub end: i64,
    /// The picture that shows at the start.
    pub first: i64,
    /// The first keyframe from there on that can be copied, unless it comes after the end.
    pub keyframe: Option<i64>,
    /// How far the video is decoded ahead of what it shows at that keyframe.
    pub delay: i64,
}

impl Plan {
    /// Leaves `input` somewhere in the middle; seek before reading on.
    pub fn make(input: &mut AVFormatContextInput, from: f64, to: f64) -> Result<Self, TrimError> {
        let video = input
            .streams()
            .iter()
            .position(source::is_video)
            .ok_or(TrimError::NoVideo)?;
        let time_base = input.streams()[video].time_base;
        let offset = source::start(input);
        let ticks = |seconds: f64| {
            let ticks = seconds * f64::from(time_base.den) / f64::from(time_base.num.max(1));
            ticks.round() as i64
        };
        let length = source::duration(input);
        if from < 0.0 || from + SLACK >= to.min(length) {
            return Err(TrimError::Empty);
        }
        let whole_end = to + SLACK >= length;
        let end = if whole_end {
            i64::MAX
        } else {
            ticks(to + offset)
        };
        let start = ticks(from + offset);
        let slack = ticks(SLACK);

        source::seek(input, from)?;
        let mut pictures = Vec::new();
        let mut keyframe = None;
        while let Some(packet) = input.read_packet()? {
            if usize::try_from(packet.stream_index) != Ok(video) {
                continue;
            }
            let Some(picture) = Picture::of(&packet) else {
                continue;
            };
            let after_start = picture.key && picture.shown > start + slack;
            if picture.decoded >= end.saturating_sub(slack) {
                break;
            }
            match keyframe {
                Some(Picture { shown, .. }) if picture.shown > shown => break,
                None if after_start
                    && header::starts_over(&input.streams()[video].codecpar(), &packet) =>
                {
                    keyframe = Some(picture);
                }
                _ => {}
            }
            pictures.push(picture);
        }
        let first = pictures
            .iter()
            .filter(|picture| picture.shown <= start + slack)
            .max_by_key(|picture| picture.shown)
            .or_else(|| pictures.iter().min_by_key(|picture| picture.shown))
            .ok_or(TrimError::Empty)?;
        let keyframe = if first.key {
            Some(*first)
        } else {
            keyframe.filter(|key| key.shown < end.saturating_sub(slack))
        };
        Ok(Self {
            video,
            time_base,
            start,
            end,
            first: first.shown,
            keyframe: keyframe.map(|key| key.shown),
            delay: keyframe.map_or(0, |key| (key.shown - key.decoded).max(0)),
        })
    }

    /// Whether the piece starts between two keyframes, so its start has to be encoded again.
    pub fn needs_lead(&self) -> bool {
        self.keyframe != Some(self.first)
    }

    /// Where the part that is encoded again ends.
    pub fn lead_end(&self) -> i64 {
        self.keyframe.unwrap_or(self.end)
    }

    /// Whether something at `time` in ticks of `base` comes too late to be in the piece.
    pub fn is_past(&self, time: i64, base: ffi::AVRational) -> bool {
        self.end != i64::MAX
            && source::seconds(time, base) >= source::seconds(self.end, self.time_base) - SLACK
    }
}

#[derive(Debug, Clone, Copy)]
struct Picture {
    shown: i64,
    decoded: i64,
    key: bool,
}

impl Picture {
    fn of(packet: &AVPacket) -> Option<Self> {
        let shown = shown_at(packet)?;
        Some(Self {
            shown,
            decoded: if packet.dts == ffi::AV_NOPTS_VALUE {
                shown
            } else {
                packet.dts
            },
            key: is_key(packet),
        })
    }
}

pub(super) fn shown_at(packet: &AVPacket) -> Option<i64> {
    [packet.pts, packet.dts]
        .into_iter()
        .find(|time| *time != ffi::AV_NOPTS_VALUE)
}

pub(super) fn is_key(packet: &AVPacket) -> bool {
    packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0
}
