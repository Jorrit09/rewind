use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use crate::clip::{Codec, VideoInfo};

const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOP_LEVEL_BOXES: usize = 64;
const FIXED_16_16: f64 = 65536.0;

/// Reads duration, size, frame rate and codec from an MP4's `moov` box without decoding anything.
pub fn probe(path: &Path) -> io::Result<VideoInfo> {
    let mut file = File::open(path)?;
    let moov = read_moov(&mut file)?;
    parse_moov(&moov)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a playable MP4"))
}

fn read_moov(file: &mut File) -> io::Result<Vec<u8>> {
    let length = file.metadata()?.len();
    let mut position = 0;
    for _ in 0..MAX_TOP_LEVEL_BOXES {
        if position + 8 > length {
            break;
        }
        file.seek(SeekFrom::Start(position))?;
        let mut header = [0; 16];
        file.read_exact(&mut header[..8])?;
        let mut size = u64::from(u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]));
        let mut header_size = 8;
        if size == 1 {
            file.read_exact(&mut header[8..])?;
            size = u64::from_be_bytes(header[8..16].try_into().unwrap_or_default());
            header_size = 16;
        } else if size == 0 {
            size = length - position;
        }
        let Some(end) = position.checked_add(size) else {
            break;
        };
        if size < header_size || end > length {
            break;
        }
        if &header[4..8] == b"moov" {
            let body = size - header_size;
            if body > MAX_MOOV_BYTES {
                break;
            }
            let mut moov = vec![0; usize::try_from(body).unwrap_or_default()];
            file.read_exact(&mut moov)?;
            return Ok(moov);
        }
        position = end;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "no moov box"))
}

fn parse_moov(moov: &[u8]) -> Option<VideoInfo> {
    let mut movie_duration = None;
    let mut video = None;
    for (kind, body) in boxes(moov) {
        match kind {
            b"mvhd" => movie_duration = movie_header(body),
            b"trak" if video.is_none() => video = video_track(body),
            _ => {}
        }
    }
    let video = video?;
    let duration = movie_duration
        .filter(|d| !d.is_zero())
        .unwrap_or(video.duration);
    Some(VideoInfo {
        duration,
        width: video.width,
        height: video.height,
        fps: video.fps,
        codec: video.codec,
    })
}

struct VideoTrack {
    duration: Duration,
    width: u32,
    height: u32,
    fps: f32,
    codec: Codec,
}

fn video_track(trak: &[u8]) -> Option<VideoTrack> {
    let (header_width, header_height) = child(trak, b"tkhd").and_then(track_size).unwrap_or((0, 0));
    let mdia = child(trak, b"mdia")?;
    if handler(child(mdia, b"hdlr")?)? != *b"vide" {
        return None;
    }
    let (timescale, units) = media_header(child(mdia, b"mdhd")?)?;
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let (codec, entry_width, entry_height) = sample_entry(child(stbl, b"stsd")?)?;
    let duration = seconds(units, timescale)?;
    let fps = child(stbl, b"stts")
        .and_then(|stts| frame_rate(stts, timescale))
        .unwrap_or(0.0);
    Some(VideoTrack {
        duration,
        width: if entry_width > 0 {
            entry_width
        } else {
            header_width
        },
        height: if entry_height > 0 {
            entry_height
        } else {
            header_height
        },
        fps,
        codec,
    })
}

fn movie_header(body: &[u8]) -> Option<Duration> {
    let (timescale, units) = match *body.first()? {
        0 => (be32(body, 12)?, u64::from(be32(body, 16)?)),
        1 => (be32(body, 20)?, be64(body, 24)?),
        _ => return None,
    };
    seconds(units, timescale)
}

fn seconds(units: u64, timescale: u32) -> Option<Duration> {
    if timescale == 0 {
        return None;
    }
    Duration::try_from_secs_f64(units as f64 / f64::from(timescale)).ok()
}

fn media_header(body: &[u8]) -> Option<(u32, u64)> {
    let (timescale, units) = match *body.first()? {
        0 => (be32(body, 12)?, u64::from(be32(body, 16)?)),
        1 => (be32(body, 20)?, be64(body, 24)?),
        _ => return None,
    };
    (timescale > 0).then_some((timescale, units))
}

fn track_size(body: &[u8]) -> Option<(u32, u32)> {
    let offset = match *body.first()? {
        0 => 76,
        1 => 88,
        _ => return None,
    };
    let width = f64::from(be32(body, offset)?) / FIXED_16_16;
    let height = f64::from(be32(body, offset + 4)?) / FIXED_16_16;
    Some((width.round() as u32, height.round() as u32))
}

fn handler(body: &[u8]) -> Option<[u8; 4]> {
    body.get(8..12)?.try_into().ok()
}

fn sample_entry(stsd: &[u8]) -> Option<(Codec, u32, u32)> {
    if be32(stsd, 4)? == 0 {
        return None;
    }
    let entry = stsd.get(8..)?;
    let kind: [u8; 4] = entry.get(4..8)?.try_into().ok()?;
    let width = u32::from(be16(entry, 32).unwrap_or(0));
    let height = u32::from(be16(entry, 34).unwrap_or(0));
    Some((Codec::from_fourcc(kind), width, height))
}

/// Clips only get a frame when the screen changes, so this is the average: what a game
/// actually rendered, or less on a desktop that barely moved.
fn frame_rate(stts: &[u8], timescale: u32) -> Option<f32> {
    let entries = usize::try_from(be32(stts, 4)?).ok()?;
    let (mut frames, mut units) = (0.0, 0.0);
    for i in 0..entries {
        let count = f64::from(be32(stts, 8 + i * 8)?);
        frames += count;
        units += count * f64::from(be32(stts, 12 + i * 8)?);
    }
    (units > 0.0).then(|| (frames * f64::from(timescale) / units) as f32)
}

fn child<'a>(parent: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(parent)
        .find(|(k, _)| *k == kind)
        .map(|(_, body)| body)
}

fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = usize::try_from(be32(rest, 0)?).ok()?;
        let kind: &[u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let (header, size) = match size {
            0 => (8, rest.len()),
            1 => (16, usize::try_from(be64(rest, 8)?).ok()?),
            size => (8, size),
        };
        if size < header || size > rest.len() {
            return None;
        }
        let body = &rest[header..size];
        rest = &rest[size..];
        Some((kind, body))
    })
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

#[cfg(test)]
mod tests;
