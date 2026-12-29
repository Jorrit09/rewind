use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use rewind_core::config::ShrinkFps;
use rewind_core::paths;
use rewind_core::shrink::{Activity, IdleRules, ShrinkJob, ShrinkOutcome, ShrinkQueue};
use rewind_core::thumbnail::Thumbnails;
use rewind_core::tray;
use rewind_core::unfinished::{leftover_files, replaced_files, shrinking_path};
use rewind_media::is_shrunk;
use rewind_platform_windows::{
    ChildProcess, CpuMeter, ReplaceError, finish_replacing, fullscreen_app, on_battery,
    replace_file,
};

const TICK: Duration = Duration::from_secs(1);
/// How often is looked whether the pc is quiet enough to begin.
const LOOK_EVERY: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// Shrinks saved clips one by one in a separate low-priority process while the pc is idle,
/// and replaces each clip once its smaller version has been checked.
#[derive(Clone)]
pub struct Shrinker {
    shared: Arc<Shared>,
}

struct Shared {
    enabled: AtomicBool,
    max_fps: AtomicU32,
    game_in_focus: AtomicBool,
    folder_changed: AtomicBool,
    queue: Mutex<ShrinkQueue>,
    progress: Mutex<Progress>,
    /// Sleeps while there is nothing to shrink.
    worker: OnceLock<Thread>,
}

#[derive(Default)]
struct Progress {
    running: bool,
    done: usize,
    retry_at: Option<Instant>,
}

struct Running {
    file: Shrinking,
    process: ChildProcess,
    started: Instant,
}

struct Shrinking {
    clip: PathBuf,
    output: PathBuf,
    /// The pictures of the clip, named after its size and time, so they tell when it changes.
    pictures: Option<Thumbnails>,
}

impl Shrinker {
    pub fn start(enabled: bool, fps: ShrinkFps, clips_dir: &Path) -> Self {
        let queue = ShrinkQueue::load(&paths::shrink_queue_file());
        let shrinker = Self::new(enabled, fps, queue);
        let worker = shrinker.clone();
        let clips_dir = clips_dir.to_owned();
        if let Err(error) = std::thread::Builder::new()
            .name("shrinker".to_owned())
            .spawn(move || {
                clean_up(&clips_dir);
                worker.run();
            })
        {
            tracing::warn!("cannot start the shrinker: {error}");
        }
        shrinker
    }

    fn new(enabled: bool, fps: ShrinkFps, queue: ShrinkQueue) -> Self {
        Self {
            shared: Arc::new(Shared {
                enabled: AtomicBool::new(enabled),
                max_fps: AtomicU32::new(fps.limit().unwrap_or(0)),
                game_in_focus: AtomicBool::new(false),
                folder_changed: AtomicBool::new(false),
                queue: Mutex::new(queue),
                progress: Mutex::new(Progress::default()),
                worker: OnceLock::new(),
            }),
        }
    }

    pub fn configure(&self, enabled: bool, fps: ShrinkFps) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
        self.shared
            .max_fps
            .store(fps.limit().unwrap_or(0), Ordering::Relaxed);
        self.wake();
    }

    /// Lets go of the clip that is being shrunk, so it can move to the new folder too.
    pub fn clips_folder_changed(&self, from: &Path, to: &Path) {
        if let Err(error) = self.queue().folder_changed(from, to) {
            tracing::warn!("cannot update the shrink queue: {error}");
        }
        self.shared.folder_changed.store(true, Ordering::Relaxed);
        self.wake();
    }

    pub fn set_game_in_focus(&self, in_focus: bool) {
        self.shared.game_in_focus.store(in_focus, Ordering::Relaxed);
    }

    pub fn add(&self, clip: &Path) {
        if let Err(error) = self.queue().add(clip) {
            tracing::warn!(clip = %clip.display(), "cannot add the clip to the shrink queue: {error}");
        }
        self.wake();
    }

    fn wake(&self) {
        if let Some(worker) = self.shared.worker.get() {
            worker.unpark();
        }
    }

    fn has_work(&self) -> bool {
        let waiting = !self.queue().is_empty();
        if !waiting {
            self.progress().done = 0;
        }
        waiting && self.shared.enabled.load(Ordering::Relaxed)
    }

    pub fn label(&self) -> Option<String> {
        let waiting = self.queue().len();
        let progress = self.progress();
        tray::shrink_label(progress.running, progress.done, waiting)
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, ShrinkQueue> {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.shared
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        let Ok(exe) = std::env::current_exe() else {
            tracing::warn!("cannot find the Rewind program, clips are not shrunk");
            return;
        };
        let _ = self.shared.worker.set(std::thread::current());
        let mut rules = IdleRules::default();
        let mut cpu = CpuMeter::default();
        let mut running: Option<Running> = None;
        let mut replacing: Option<Shrinking> = None;
        let mut child_cpu = Duration::ZERO;
        loop {
            if running.is_some() || replacing.is_some() {
                std::thread::sleep(TICK);
            } else if self.has_work() {
                std::thread::sleep(LOOK_EVERY);
            } else {
                while !self.has_work() {
                    std::thread::park();
                }
                // What the pc did meanwhile is not known.
                rules = IdleRules::default();
                cpu = CpuMeter::default();
            }
            let child_now = running
                .as_ref()
                .map_or(Duration::ZERO, |r| r.process.cpu_time());
            let activity = Activity {
                game: self.shared.game_in_focus.load(Ordering::Relaxed),
                fullscreen: fullscreen_app(),
                on_battery: on_battery(),
                other_cpu: cpu.sample(child_now.saturating_sub(child_cpu)),
            };
            child_cpu = child_now;
            let enabled = self.shared.enabled.load(Ordering::Relaxed);
            let folder_changed = self.shared.folder_changed.swap(false, Ordering::Relaxed);
            let allowed = rules.may_shrink(&activity, Instant::now(), running.is_some())
                && enabled
                && !folder_changed;

            if let Some(mut current) = running.take() {
                if !allowed {
                    current.process.stop();
                    let _ = std::fs::remove_file(&current.file.output);
                    tracing::info!(clip = %current.file.clip.display(), reason = reason(enabled, folder_changed, &activity), "shrinking stopped, it starts again later");
                    self.progress().running = false;
                    child_cpu = Duration::ZERO;
                    continue;
                }
                match current.process.exit_code() {
                    Ok(None) => {
                        running = Some(current);
                        continue;
                    }
                    Ok(Some(code)) => {
                        child_cpu = Duration::ZERO;
                        replacing = self.finished(current, ShrinkOutcome::from_code(code));
                    }
                    Err(error) => {
                        tracing::warn!("cannot follow the shrink process: {error}");
                        child_cpu = Duration::ZERO;
                        replacing = self.finished(current, ShrinkOutcome::Failed);
                    }
                }
            }

            if let Some(file) = replacing.take() {
                replacing = self.replace(file);
                if replacing.is_some() {
                    continue;
                }
            }
            if !allowed {
                continue;
            }
            if self
                .progress()
                .retry_at
                .is_some_and(|at| Instant::now() < at)
            {
                continue;
            }
            running = self.start_next(&exe);
        }
    }

    fn start_next(&self, exe: &Path) -> Option<Running> {
        loop {
            let next = match self.queue().next(Path::exists) {
                Ok(next) => next,
                Err(error) => {
                    tracing::warn!("cannot update the shrink queue: {error}");
                    return None;
                }
            };
            let Some(clip) = next else {
                self.progress().done = 0;
                return None;
            };
            match is_shrunk(&clip) {
                Ok(true) => {
                    tracing::info!(clip = %clip.display(), "the clip is already small, skipping it");
                    self.leave_queue(&clip);
                    continue;
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(clip = %clip.display(), "cannot read the clip: {error}");
                    self.give_up_once(&clip);
                    continue;
                }
            }
            let output = shrinking_path(&clip);
            let pictures = pictures_of(&clip);
            let job = ShrinkJob {
                input: clip.clone(),
                output: output.clone(),
                max_fps: Some(self.shared.max_fps.load(Ordering::Relaxed)).filter(|&fps| fps > 0),
            };
            return match ChildProcess::start(exe, job.args()) {
                Ok(process) => {
                    tracing::info!(clip = %clip.display(), "shrinking a clip");
                    self.progress().running = true;
                    Some(Running {
                        file: Shrinking {
                            clip,
                            output,
                            pictures,
                        },
                        process,
                        started: Instant::now(),
                    })
                }
                Err(error) => {
                    tracing::warn!("cannot start the shrink process: {error}");
                    None
                }
            };
        }
    }

    fn finished(&self, run: Running, outcome: ShrinkOutcome) -> Option<Shrinking> {
        self.progress().running = false;
        let seconds = run.started.elapsed().as_secs();
        let file = run.file;
        match outcome {
            ShrinkOutcome::Shrunk => {
                tracing::info!(clip = %file.clip.display(), seconds, "clip shrunk and checked, replacing it");
                return Some(file);
            }
            ShrinkOutcome::NotSmaller => {
                tracing::info!(clip = %file.clip.display(), "the shrunk clip was not smaller, keeping the original");
                self.leave_queue(&file.clip);
            }
            ShrinkOutcome::Failed => {
                let _ = std::fs::remove_file(&file.output);
                self.give_up_once(&file.clip);
            }
        }
        None
    }

    fn replace(&self, file: Shrinking) -> Option<Shrinking> {
        let Shrinking {
            clip,
            output,
            pictures,
        } = file;
        if pictures_of(&clip) != pictures {
            tracing::info!(clip = %clip.display(), "the clip changed while it was shrunk, leaving it for now");
            let _ = std::fs::remove_file(&output);
            return None;
        }
        match replace_file(&clip, &output) {
            Ok(()) => {
                keep_pictures(pictures, &clip);
                let size = std::fs::metadata(&clip).map(|m| m.len()).unwrap_or(0);
                tracing::info!(clip = %clip.display(), size, "clip replaced by its smaller version");
                self.leave_queue(&clip);
                None
            }
            Err(ReplaceError::InUse) => Some(Shrinking {
                clip,
                output,
                pictures,
            }),
            Err(error) => {
                tracing::warn!(clip = %clip.display(), "cannot replace the clip: {error}");
                let _ = std::fs::remove_file(&output);
                self.give_up_once(&clip);
                None
            }
        }
    }

    fn leave_queue(&self, clip: &Path) {
        if let Err(error) = self.queue().finished(clip) {
            tracing::warn!("cannot update the shrink queue: {error}");
        }
        self.progress().done += 1;
    }

    fn give_up_once(&self, clip: &Path) {
        match self.queue().failed(clip) {
            Ok(true) => {
                tracing::warn!(clip = %clip.display(), "shrinking failed too often, keeping the original");
                self.progress().done += 1;
            }
            Ok(false) => {
                tracing::info!(clip = %clip.display(), "shrinking failed, trying again later");
                self.progress().retry_at = Some(Instant::now() + RETRY_AFTER);
            }
            Err(error) => tracing::warn!("cannot update the shrink queue: {error}"),
        }
    }
}

fn pictures_of(clip: &Path) -> Option<Thumbnails> {
    Thumbnails::of_clip(&paths::thumbnails_dir(), clip).ok()
}

fn keep_pictures(before: Option<Thumbnails>, clip: &Path) {
    if let (Some(before), Some(after)) = (before, pictures_of(clip))
        && before.exist()
        && let Err(error) = before.move_to(&after)
    {
        tracing::debug!("cannot keep the pictures of the shrunk clip: {error}");
    }
}

fn reason(enabled: bool, folder_changed: bool, activity: &Activity) -> &'static str {
    if !enabled {
        "turned off"
    } else if folder_changed {
        "the clips folder changed"
    } else if activity.game {
        "a game is in focus"
    } else if activity.fullscreen {
        "a fullscreen app is open"
    } else if activity.on_battery {
        "running on battery"
    } else {
        "the pc is busy"
    }
}

fn clean_up(clips_dir: &Path) {
    for backup in replaced_files(clips_dir) {
        match finish_replacing(&backup) {
            Ok(()) => tracing::info!(file = %backup.display(), "finished replacing a clip"),
            Err(error) => {
                tracing::warn!(file = %backup.display(), "cannot finish replacing a clip: {error}")
            }
        }
    }
    for leftover in leftover_files(clips_dir) {
        match std::fs::remove_file(&leftover) {
            Ok(()) => tracing::info!(file = %leftover.display(), "removed a half-written clip"),
            Err(error) => {
                tracing::warn!(file = %leftover.display(), "cannot remove a half-written clip: {error}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shrinker(dir: &Path) -> Shrinker {
        let queue = ShrinkQueue::load(&dir.join("queue.toml"));
        Shrinker::new(true, ShrinkFps::Original, queue)
    }

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn shrunk(clip: &Path) -> Shrinking {
        let output = shrinking_path(clip);
        std::fs::write(&output, b"small").unwrap();
        Shrinking {
            clip: clip.to_owned(),
            output,
            pictures: pictures_of(clip),
        }
    }

    #[test]
    fn sleeps_until_there_is_a_clip_to_shrink() {
        let dir = tempfile::tempdir().unwrap();
        let shrinker = shrinker(dir.path());
        assert!(!shrinker.has_work());
        shrinker.add(&file(dir.path(), "a.mp4", b"large clip"));
        assert!(shrinker.has_work());
        shrinker.configure(false, ShrinkFps::Original);
        assert!(!shrinker.has_work());
        shrinker.configure(true, ShrinkFps::Original);
        assert!(shrinker.has_work());
    }

    #[test]
    fn the_smaller_clip_takes_the_place_of_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let shrinker = shrinker(dir.path());
        let clip = file(dir.path(), "a.mp4", b"large clip");
        shrinker.add(&clip);
        assert!(shrinker.replace(shrunk(&clip)).is_none());
        assert_eq!(std::fs::read(&clip).unwrap(), b"small");
        assert!(!shrinker.has_work());
    }

    #[test]
    fn a_clip_that_changed_meanwhile_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let shrinker = shrinker(dir.path());
        let clip = file(dir.path(), "a.mp4", b"large clip");
        shrinker.add(&clip);
        let result = shrunk(&clip);
        let output = result.output.clone();
        std::fs::write(&clip, b"another, longer clip").unwrap();
        assert!(shrinker.replace(result).is_none());
        assert_eq!(std::fs::read(&clip).unwrap(), b"another, longer clip");
        assert!(!output.exists());
        assert!(shrinker.has_work());
    }

    #[test]
    fn a_clip_that_keeps_failing_leaves_the_queue_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let shrinker = shrinker(dir.path());
        let clip = file(dir.path(), "a.mp4", b"large clip");
        shrinker.add(&clip);
        let mut tries = 0;
        while shrinker.has_work() && tries < 10 {
            shrinker.give_up_once(&clip);
            tries += 1;
        }
        assert_eq!(tries, 3);
        assert_eq!(std::fs::read(&clip).unwrap(), b"large clip");
    }
}
