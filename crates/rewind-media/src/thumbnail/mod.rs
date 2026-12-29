mod colors;
pub(crate) mod encode;
mod picture;
mod video;

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rewind_core::thumbnail::{
    POSTER_HEIGHT, POSTER_WIDTH, STRIP_FRAME_HEIGHT, STRIP_FRAME_WIDTH, STRIP_FRAMES,
    TEMPORARY_SUFFIX, Thumbnails,
};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::error::RsmpegError;

use crate::codec::c_path;
use picture::Canvas;
use video::Video;

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("the path is not valid UTF-8 or contains a NUL")]
    Path,
    #[error("the clip has no video")]
    NoVideo,
    #[error("FFmpeg has no {0}")]
    Missing(&'static str),
    #[error("cannot write the picture: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Ffmpeg(#[from] RsmpegError),
}

/// Makes the poster and the hover preview of `clip`, decoding on the graphics card when it
/// can. Each picture is written next to its final name first, so a reader never sees half of one.
pub fn make_thumbnails(clip: &Path, thumbnails: &Thumbnails) -> Result<(), PictureError> {
    make(clip, thumbnails, true)
}

fn make(clip: &Path, thumbnails: &Thumbnails, on_gpu: bool) -> Result<(), PictureError> {
    let path = c_path(clip).ok_or(PictureError::Path)?;
    let mut input = AVFormatContextInput::open(&path)?;
    let mut video = match Video::open(&input, on_gpu) {
        Err(_) if on_gpu => Video::open(&input, false)?,
        video => video?,
    };
    let duration_us = input.duration.max(0);

    let mut poster = Canvas::new(POSTER_WIDTH, POSTER_HEIGHT, 1)?;
    let mut strip = Canvas::new(STRIP_FRAME_WIDTH, STRIP_FRAME_HEIGHT, STRIP_FRAMES)?;
    for slot in 0..STRIP_FRAMES {
        let at_us = slot_time(duration_us, slot);
        let frame = match video.frame_at(&mut input, at_us) {
            Err(error) if video.on_gpu() => {
                tracing::debug!(
                    "decoding on the graphics card failed, using the processor: {error}"
                );
                video = Video::open(&input, false)?;
                video.frame_at(&mut input, at_us)?
            }
            frame => frame?,
        };
        let Some(frame) = frame else {
            continue;
        };
        let turns = video.quarter_turns();
        strip.draw(&frame, slot, turns)?;
        if slot == STRIP_FRAMES / 2 || !poster.drawn() {
            poster.draw(&frame, 0, turns)?;
        }
    }
    if !poster.drawn() {
        return Err(PictureError::NoVideo);
    }
    if let Some(dir) = thumbnails.poster.parent() {
        fs::create_dir_all(dir)?;
    }
    write(&thumbnails.strip, &encode::jpeg(strip.frame())?)?;
    write(&thumbnails.poster, &encode::jpeg(poster.frame())?)
}

fn slot_time(duration_us: i64, slot: u32) -> i64 {
    let fraction = (f64::from(slot) + 0.5) / f64::from(STRIP_FRAMES);
    (duration_us as f64 * fraction) as i64
}

pub(crate) fn write(file: &Path, data: &[u8]) -> Result<(), PictureError> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(format!(
        ".{}-{}.{TEMPORARY_SUFFIX}",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temporary, data)?;
    if let Err(error) = fs::rename(&temporary, file) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
