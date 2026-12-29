mod header;
mod lead;
mod plan;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rsmpeg::avcodec::AVPacket;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

use crate::codec::{Output, c_path};
use crate::player::PlayerError;
use crate::shrink::{ShrinkError, verify};
use crate::source;
use header::InFront;
use lead::Lead;
use plan::{Plan, is_key, shown_at};

#[derive(Debug, thiserror::Error)]
pub enum TrimError {
    #[error("trimming was stopped")]
    Stopped,
    #[error("the clip has no video")]
    NoVideo,
    #[error("there is nothing between the start and the end")]
    Empty,
    #[error("this kind of video cannot be trimmed")]
    Unsupported,
    #[error(transparent)]
    Read(#[from] PlayerError),
    #[error(transparent)]
    Write(#[from] ShrinkError),
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

/// Writes the part of `clip` from `from` to `to` seconds to `output` and checks it.
///
/// Video can only be copied from a keyframe on, so what comes before the first one is encoded
/// again and the rest stays as it is, just like the sound. An unfinished `output` is removed.
pub fn trim(
    clip: &Path,
    output: &Path,
    from: f64,
    to: f64,
    stop: &AtomicBool,
) -> Result<(), TrimError> {
    trim_on(clip, output, from, to, stop, true)
}

fn trim_on(
    clip: &Path,
    output: &Path,
    from: f64,
    to: f64,
    stop: &AtomicBool,
    on_gpu: bool,
) -> Result<(), TrimError> {
    let result = write(clip, output, from, to, stop, on_gpu).and_then(|expected| {
        verify::verify_piece(output, &expected)?;
        Ok(())
    });
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

fn write(
    clip: &Path,
    output: &Path,
    from: f64,
    to: f64,
    stop: &AtomicBool,
    on_gpu: bool,
) -> Result<verify::Piece, TrimError> {
    let mut input = source::open(clip)?;
    let plan = Plan::make(&mut input, from, to)?;
    let lead = if plan.needs_lead() {
        Some(Lead::encode(clip, &plan, stop, on_gpu)?)
    } else {
        None
    };

    let mut output =
        Output::create(&c_path(output).ok_or(ShrinkError::Path)?).map_err(ShrinkError::from)?;
    let mut tracks = tracks(&input, &plan, lead.as_ref(), &mut output)?;
    output.start().map_err(ShrinkError::from)?;
    if let Some(track) = tracks.get_mut(plan.video).and_then(Option::as_mut) {
        for packet in lead.into_iter().flat_map(|lead| lead.packets) {
            track.write(packet, &mut output)?;
        }
    }

    source::seek(&mut input, from)?;
    while tracks.iter().flatten().any(|track| !track.done) {
        if stop.load(Ordering::Relaxed) {
            return Err(TrimError::Stopped);
        }
        let Some(packet) = input.read_packet()? else {
            break;
        };
        let index = usize::try_from(packet.stream_index).unwrap_or(usize::MAX);
        if let Some(Some(track)) = tracks.get_mut(index) {
            track.copy(packet, &plan, &mut output)?;
        }
    }
    let sounds = tracks.iter().flatten().count() - 1;
    output.finish().map_err(ShrinkError::from)?;
    Ok(verify::Piece {
        seconds: to.min(source::duration(&input)) - from,
        sounds,
    })
}

/// A stream of the clip that ends up in the piece.
struct Track {
    index: usize,
    base: ffi::AVRational,
    start: i64,
    kind: Kind,
    done: bool,
}

enum Kind {
    Video {
        copying: bool,
        /// The latest picture so far, which can come before earlier ones in the file.
        latest: i64,
        header: Option<InFront>,
    },
    Sound,
}

fn tracks(
    input: &AVFormatContextInput,
    plan: &Plan,
    lead: Option<&Lead>,
    output: &mut Output,
) -> Result<Vec<Option<Track>>, TrimError> {
    let mut tracks = Vec::new();
    for (index, stream) in input.streams().iter().enumerate() {
        let base = stream.time_base;
        let codecpar = stream.codecpar();
        let (kind, codecpar) = if index == plan.video {
            let header = lead
                .filter(|_| plan.keyframe.is_some())
                .map(|_| InFront::new(&codecpar, base))
                .transpose()?;
            let codecpar = lead.map_or_else(|| codecpar.clone(), |lead| lead.codecpar.clone());
            let kind = Kind::Video {
                copying: false,
                latest: i64::MIN,
                header,
            };
            (kind, codecpar)
        } else if codecpar.codec_type == ffi::AVMEDIA_TYPE_AUDIO {
            (Kind::Sound, codecpar.clone())
        } else {
            tracks.push(None);
            continue;
        };
        tracks.push(Some(Track {
            index: output.stream_count(),
            base,
            start: unsafe { ffi::av_rescale_q(plan.start, plan.time_base, base) },
            done: index == plan.video && plan.keyframe.is_none(),
            kind,
        }));
        output.add(stream, codecpar, base);
    }
    Ok(tracks)
}

impl Track {
    /// Writes a packet of the original when it belongs to the piece.
    fn copy(
        &mut self,
        mut packet: AVPacket,
        plan: &Plan,
        output: &mut Output,
    ) -> Result<(), TrimError> {
        let Some(shown) = shown_at(&packet).filter(|_| !self.done) else {
            return Ok(());
        };
        let decoded = match packet.dts {
            ffi::AV_NOPTS_VALUE => shown,
            dts => dts,
        };
        let between = matches!(self.kind, Kind::Video { latest, .. } if shown < latest);
        if plan.is_past(decoded, self.base) && !between {
            self.done = true;
            return Ok(());
        }
        packet.set_flags(packet.flags & !(ffi::AV_PKT_FLAG_DISCARD as i32));
        match &mut self.kind {
            Kind::Video {
                copying,
                latest,
                header,
            } => {
                *copying |= is_key(&packet) && Some(shown) == plan.keyframe;
                if !*copying || Some(shown) < plan.keyframe {
                    return Ok(());
                }
                *latest = shown.max(*latest);
                packet.set_pts(shown.max(plan.start));
                packet.set_dts(decoded);
                if packet.pts < plan.end && packet.pts.saturating_add(packet.duration) > plan.end {
                    packet.set_duration(plan.end - packet.pts);
                }
                if let Some(header) = header {
                    packet = header.add(packet)?;
                }
            }
            // One that ends at the start prepares the decoder for the next.
            Kind::Sound if shown + packet.duration < self.start => return Ok(()),
            Kind::Sound => {}
        }
        self.write(packet, output)
    }

    fn write(&self, mut packet: AVPacket, output: &mut Output) -> Result<(), TrimError> {
        packet.set_pts(packet.pts - self.start);
        packet.set_dts(packet.dts - self.start);
        output
            .write(packet, self.base, self.index)
            .map_err(|error| ShrinkError::from(error).into())
    }
}

#[cfg(test)]
mod tests;
