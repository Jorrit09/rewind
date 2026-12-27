use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use rewind_core::thumbnail::Thumbnails;
use rewind_media::make_thumbnails;
use rewind_platform_windows::{enter_background_mode, fullscreen_app, own_window_in_front};

const BACKFILL_THREAD: &str = "backfill";
/// The recorder makes a new clip's pictures itself right after saving it.
const LEAVE_NEW_CLIPS_FOR: Duration = Duration::from_secs(120);
const WAIT_WHILE_GAMING: Duration = Duration::from_secs(10);

pub struct Missing {
    pub clip: PathBuf,
    pub modified: SystemTime,
    pub pictures: Thumbnails,
}

/// Makes the pictures of clips that have none, such as clips saved by other apps, one at a time.
pub fn start() -> Option<Sender<Vec<Missing>>> {
    let (missing, wanted) = mpsc::channel();
    thread::Builder::new()
        .name(BACKFILL_THREAD.to_owned())
        .spawn(move || backfill(&wanted))
        .inspect_err(|error| tracing::error!("cannot start the backfill thread: {error}"))
        .ok()
        .map(|_| missing)
}

fn backfill(wanted: &Receiver<Vec<Missing>>) {
    enter_background_mode();
    let mut tried = HashSet::new();
    let mut queue = Vec::new();
    loop {
        if queue.is_empty() {
            match wanted.recv() {
                Ok(list) => queue = list,
                Err(_) => return,
            }
        }
        while let Ok(newer) = wanted.try_recv() {
            queue = newer;
        }
        queue.reverse();
        while let Some(next) = queue.pop() {
            if wanted_now(&next, &tried) {
                wait_while_gaming();
                tried.insert(next.clip.clone());
                make(&next);
            }
            if let Ok(newer) = wanted.try_recv() {
                queue = newer;
                break;
            }
        }
    }
}

/// Holds back work on the disk while a game fills the screen.
pub fn wait_while_gaming() {
    while fullscreen_app() && !own_window_in_front() {
        thread::sleep(WAIT_WHILE_GAMING);
    }
}

fn wanted_now(missing: &Missing, tried: &HashSet<PathBuf>) -> bool {
    !tried.contains(&missing.clip)
        && missing
            .modified
            .elapsed()
            .is_ok_and(|age| age >= LEAVE_NEW_CLIPS_FOR)
        && !missing.pictures.exist()
}

fn make(missing: &Missing) {
    let result = std::panic::catch_unwind(|| make_thumbnails(&missing.clip, &missing.pictures));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(clip = %missing.clip.display(), "cannot make the clip's pictures: {error}");
        }
        Err(_) => {
            tracing::error!(clip = %missing.clip.display(), "making the clip's pictures crashed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing(dir: &std::path::Path, age: Duration) -> Missing {
        Missing {
            clip: dir.join("clip.mp4"),
            modified: SystemTime::now() - age,
            pictures: Thumbnails::new(dir, 1, 1),
        }
    }

    #[test]
    fn only_older_clips_without_pictures_that_were_not_tried_are_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let old = missing(dir.path(), LEAVE_NEW_CLIPS_FOR * 2);
        let mut tried = HashSet::new();
        assert!(wanted_now(&old, &tried));
        assert!(!wanted_now(&missing(dir.path(), Duration::ZERO), &tried));
        tried.insert(old.clip.clone());
        assert!(!wanted_now(&old, &tried));
        std::fs::write(&old.pictures.poster, b"").unwrap();
        std::fs::write(&old.pictures.strip, b"").unwrap();
        assert!(!wanted_now(&old, &HashSet::new()));
    }
}
