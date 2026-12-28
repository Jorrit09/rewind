use std::fs::{self, OpenOptions};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use rewind_core::audio::AudioFormat;
use rewind_core::banner::SaveFailure;
use rewind_core::buffer::Clip;
use rewind_core::naming::CLIP_EXTENSION;
use rsmpeg::ffi;

use crate::encoder::VideoFormat;
use crate::mux::{MuxError, write_mp4_on};

const MAX_SUFFIX: u32 = 1_000;

pub struct SaveRequest {
    pub clip: Clip<Arc<VideoFormat>>,
    pub audio_format: AudioFormat,
    pub dir: PathBuf,
    pub stem: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("cannot write the clip: {0}")]
    Io(#[from] io::Error),
    #[error("cannot build the clip: {0}")]
    Mux(#[from] MuxError),
    #[error("saving crashed")]
    Crashed,
    #[error("the saver has stopped")]
    Stopped,
}

const ERROR_HANDLE_DISK_FULL: i32 = 39;
const ERROR_DISK_FULL: i32 = 112;

impl SaveError {
    pub fn failure(&self) -> SaveFailure {
        let disk_full = match self {
            Self::Io(error) => {
                error.kind() == io::ErrorKind::StorageFull
                    || matches!(
                        error.raw_os_error(),
                        Some(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL)
                    )
            }
            Self::Mux(MuxError::Ffmpeg(error)) => {
                error.raw_error() == Some(ffi::AVERROR(ffi::ENOSPC))
            }
            _ => false,
        };
        if disk_full {
            SaveFailure::DiskFull
        } else {
            SaveFailure::Other
        }
    }
}

pub type SaveDone = Box<dyn FnOnce(Result<PathBuf, SaveError>) + Send>;

/// Saves clips one at a time on its own thread. Dropping it finishes the queued saves first.
pub const SAVER_THREAD: &str = "clip-saver";

pub struct Saver {
    jobs: Option<Sender<(SaveRequest, SaveDone)>>,
    worker: Option<JoinHandle<()>>,
}

impl Saver {
    pub fn start(on_thread_start: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let (jobs, queue) = channel::<(SaveRequest, SaveDone)>();
        let worker = std::thread::Builder::new()
            .name(SAVER_THREAD.to_owned())
            .spawn(move || {
                on_thread_start();
                for (request, done) in queue {
                    let result = panic::catch_unwind(AssertUnwindSafe(|| {
                        save_on(&request, &on_thread_start)
                    }))
                    .unwrap_or(Err(SaveError::Crashed));
                    done(result);
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            worker: Some(worker),
        })
    }

    pub fn save(&self, request: SaveRequest, done: SaveDone) {
        let Some(jobs) = &self.jobs else {
            return done(Err(SaveError::Stopped));
        };
        if let Err(rejected) = jobs.send((request, done)) {
            (rejected.0.1)(Err(SaveError::Stopped));
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn save_now(request: &SaveRequest) -> Result<PathBuf, SaveError> {
    save_on(request, &|| {})
}

fn save_on(
    request: &SaveRequest,
    on_thread_start: &(dyn Fn() + Sync),
) -> Result<PathBuf, SaveError> {
    fs::create_dir_all(&request.dir)?;
    let (partial, target) = reserve(&request.dir, &request.stem)?;
    let written = write_mp4_on(
        &partial,
        &request.clip,
        request.audio_format,
        on_thread_start,
    )
    .map_err(SaveError::from)
    .and_then(|()| finish(&partial, &target));
    if let Err(error) = written {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    Ok(target)
}

fn finish(partial: &Path, target: &Path) -> Result<(), SaveError> {
    if target.exists() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    fs::rename(partial, target)?;
    Ok(())
}

fn reserve(dir: &Path, stem: &str) -> io::Result<(PathBuf, PathBuf)> {
    for number in 1..=MAX_SUFFIX {
        let name = match number {
            1 => stem.to_owned(),
            n => format!("{stem} ({n})"),
        };
        let target = dir.join(format!("{name}.{CLIP_EXTENSION}"));
        let partial = dir.join(format!("{name}.{CLIP_EXTENSION}.part"));
        if target.exists() {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
        {
            Ok(_) => return Ok((partial, target)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many clips with the same name",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_recognised() {
        let full = |error: io::Error| SaveError::from(error).failure();
        assert_eq!(
            full(io::Error::from_raw_os_error(112)),
            SaveFailure::DiskFull
        );
        assert_eq!(
            full(io::Error::from_raw_os_error(39)),
            SaveFailure::DiskFull
        );
        assert_eq!(
            full(io::ErrorKind::StorageFull.into()),
            SaveFailure::DiskFull
        );
        assert_eq!(
            full(io::ErrorKind::PermissionDenied.into()),
            SaveFailure::Other
        );
        let ffmpeg = SaveError::Mux(MuxError::Ffmpeg(rsmpeg::error::RsmpegError::AVError(
            ffi::AVERROR(ffi::ENOSPC),
        )));
        assert_eq!(ffmpeg.failure(), SaveFailure::DiskFull);
        assert_eq!(SaveError::Crashed.failure(), SaveFailure::Other);
    }

    fn request(dir: &Path) -> SaveRequest {
        SaveRequest {
            clip: Clip {
                config: Arc::new(VideoFormat {
                    codec: crate::encoder::VideoCodec::Hevc,
                    encoder: "test",
                    width: 64,
                    height: 64,
                    ten_bit: false,
                    extradata: Arc::from([]),
                }),
                video: Vec::new(),
                audio: Vec::new(),
                window: std::time::Duration::from_secs(45),
            },
            audio_format: AudioFormat::STANDARD,
            dir: dir.to_owned(),
            stem: "Rewind 2026-12-11 10-00-00".to_owned(),
        }
    }

    #[test]
    fn names_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let (first_part, first) = reserve(dir.path(), "a").unwrap();
        let (_, second) = reserve(dir.path(), "a").unwrap();
        assert_eq!(first_part.file_name().unwrap(), "a.mp4.part");
        assert_eq!(first.file_name().unwrap(), "a.mp4");
        assert_eq!(second.file_name().unwrap(), "a (2).mp4");
        fs::write(dir.path().join("b.mp4"), b"clip").unwrap();
        let (_, taken) = reserve(dir.path(), "b").unwrap();
        assert_eq!(taken.file_name().unwrap(), "b (2).mp4");
    }

    #[test]
    fn finishing_never_replaces_a_clip() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("a.mp4.part");
        let target = dir.path().join("a.mp4");
        fs::write(&partial, b"new").unwrap();
        fs::write(&target, b"old").unwrap();
        assert!(finish(&partial, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let clips = dir.path().join("new folder");
        let result = save_now(&request(&clips));
        assert!(
            matches!(result, Err(SaveError::Mux(MuxError::Empty))),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(&clips).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_that_is_a_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("taken");
        fs::write(&file, b"").unwrap();
        assert!(matches!(save_now(&request(&file)), Err(SaveError::Io(_))));
    }

    #[test]
    fn queued_saves_all_finish_before_drop_returns() {
        let dir = tempfile::tempdir().unwrap();
        let (sender, results) = channel();
        let saver = Saver::start(|| {}).unwrap();
        for _ in 0..3 {
            let sender = sender.clone();
            saver.save(
                request(dir.path()),
                Box::new(move |result| sender.send(result.is_err()).unwrap()),
            );
        }
        drop(saver);
        assert_eq!(results.try_iter().count(), 3);
    }
}
