use std::fs::{self, OpenOptions};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rewind_core::audio::AudioFormat;
use rewind_core::banner::SaveFailure;
use rewind_core::buffer::Clip;
use rewind_core::naming::{CLIP_EXTENSION, MAX_NAME_NUMBER, numbered};
use rewind_core::place::rename_new;
use rewind_core::unfinished::saving_path;
use rsmpeg::ffi;

use crate::encoder::VideoFormat;
use crate::mux::{MuxError, Pace, write_mp4_on};

/// A drive can need a moment, such as to wake up.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);

pub struct SaveRequest {
    pub clip: Clip<Arc<VideoFormat>>,
    pub audio_format: AudioFormat,
    pub dir: PathBuf,
    /// Where the clip goes when it cannot be saved in `dir`, best place first.
    pub rescue_dirs: Vec<PathBuf>,
    pub stem: String,
}

#[derive(Debug)]
pub struct Saved {
    pub path: PathBuf,
    /// Why the clip is in one of the rescue folders.
    pub rescued: Option<SaveFailure>,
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
    fn is_about_the_folder(&self) -> bool {
        matches!(self, Self::Io(_) | Self::Mux(MuxError::Ffmpeg(_)))
    }

    fn can_pass(&self) -> bool {
        self.is_about_the_folder() && self.failure() != SaveFailure::DiskFull
    }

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

pub type SaveDone = Box<dyn FnOnce(Result<Saved, SaveError>) + Send>;

/// Saves clips one at a time on its own thread. Dropping it finishes the queued saves first.
pub const SAVER_THREAD: &str = "clip-saver";

pub struct Saver {
    jobs: Option<Sender<(SaveRequest, SaveDone)>>,
    worker: Option<JoinHandle<()>>,
    /// Clips after the one that is being saved.
    waiting: Arc<AtomicUsize>,
}

impl Saver {
    pub fn start(on_thread_start: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let (jobs, queue) = channel::<(SaveRequest, SaveDone)>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let still_waiting = Arc::clone(&waiting);
        let worker = thread::Builder::new()
            .name(SAVER_THREAD.to_owned())
            .spawn(move || {
                on_thread_start();
                let pace = Pace {
                    on_thread_start: &on_thread_start,
                    hurry: &|| still_waiting.load(Ordering::Relaxed) > 0,
                };
                for (request, done) in queue {
                    still_waiting.fetch_sub(1, Ordering::Relaxed);
                    let result =
                        panic::catch_unwind(AssertUnwindSafe(|| save_or_rescue(&request, pace)))
                            .unwrap_or(Err(SaveError::Crashed));
                    done(result);
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            worker: Some(worker),
            waiting,
        })
    }

    pub fn save(&self, request: SaveRequest, done: SaveDone) {
        let Some(jobs) = &self.jobs else {
            return done(Err(SaveError::Stopped));
        };
        self.waiting.fetch_add(1, Ordering::Relaxed);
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

pub fn save_now(request: &SaveRequest) -> Result<Saved, SaveError> {
    save_or_rescue(request, Pace::default())
}

fn save_or_rescue(request: &SaveRequest, pace: Pace<'_>) -> Result<Saved, SaveError> {
    let save = |dir: &Path| save_in(dir, request, pace);
    let result = match save(&request.dir) {
        Err(error) if error.can_pass() => {
            tracing::warn!(dir = %request.dir.display(), "trying to save again: {error}");
            thread::sleep(TRY_AGAIN_AFTER);
            save(&request.dir)
        }
        result => result,
    };
    let error = match result {
        Ok(path) => {
            return Ok(Saved {
                path,
                rescued: None,
            });
        }
        Err(error) if error.is_about_the_folder() => error,
        Err(error) => return Err(error),
    };
    for dir in &request.rescue_dirs {
        tracing::warn!(dir = %dir.display(), "saving in another folder: {error}");
        match save(dir) {
            Ok(path) => {
                return Ok(Saved {
                    path,
                    rescued: Some(error.failure()),
                });
            }
            Err(error) => tracing::warn!(dir = %dir.display(), "cannot save there either: {error}"),
        }
    }
    Err(error)
}

fn save_in(dir: &Path, request: &SaveRequest, pace: Pace<'_>) -> Result<PathBuf, SaveError> {
    fs::create_dir_all(dir)?;
    let (partial, target) = reserve(dir, &request.stem)?;
    let written = write_mp4_on(&partial, &request.clip, request.audio_format, pace)
        .map_err(SaveError::from)
        .and_then(|()| finish(&partial, &target));
    if let Err(error) = written {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    Ok(target)
}

fn finish(partial: &Path, target: &Path) -> Result<(), SaveError> {
    Ok(rename_new(partial, target)?)
}

fn reserve(dir: &Path, stem: &str) -> io::Result<(PathBuf, PathBuf)> {
    for number in 1..=MAX_NAME_NUMBER {
        let name = numbered(stem, number);
        let target = dir.join(format!("{name}.{CLIP_EXTENSION}"));
        let partial = saving_path(&target);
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
                window: Duration::from_secs(45),
            },
            audio_format: AudioFormat::STANDARD,
            dir: dir.to_owned(),
            rescue_dirs: Vec::new(),
            stem: "Rewind 2026-12-11 10-00-00".to_owned(),
        }
    }

    #[test]
    fn names_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let (first_part, first) = reserve(dir.path(), "a").unwrap();
        let (_, second) = reserve(dir.path(), "a").unwrap();
        assert_eq!(first_part.file_name().unwrap(), "a.mp4.saving");
        assert_eq!(first.file_name().unwrap(), "a.mp4");
        assert_eq!(second.file_name().unwrap(), "a (2).mp4");
        fs::write(dir.path().join("b.mp4"), b"clip").unwrap();
        let (_, taken) = reserve(dir.path(), "b").unwrap();
        assert_eq!(taken.file_name().unwrap(), "b (2).mp4");
    }

    #[test]
    fn finishing_never_replaces_a_clip() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("a.mp4.saving");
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
