use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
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
        let list = match next_try(&queue) {
            Some(at) => wanted.recv_timeout(at),
            None => wanted.recv().map_err(RecvTimeoutError::from),
        };
        match list {
            Ok(newer) => queue = newer,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(newer) = wanted.try_recv() {
            queue = newer;
        }
        queue.retain(|clip| !tried.contains(&clip.pictures.poster) && !clip.pictures.exist());
        while let Some(index) = queue.iter().position(|clip| wait_for(clip).is_zero()) {
            let next = queue.remove(index);
            wait_while_gaming();
            if !next.pictures.exist() {
                make(&next);
            }
            tried.insert(next.pictures.poster);
            if let Ok(newer) = wanted.try_recv() {
                queue = newer;
                queue.retain(|clip| {
                    !tried.contains(&clip.pictures.poster) && !clip.pictures.exist()
                });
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

/// How long until the app may make the pictures of `clip`. The recorder's own clips are never from
/// the future, so one that is does not wait.
fn wait_for(clip: &Missing) -> Duration {
    clip.modified.elapsed().map_or(Duration::ZERO, |age| {
        LEAVE_NEW_CLIPS_FOR.saturating_sub(age)
    })
}

fn next_try(queue: &[Missing]) -> Option<Duration> {
    queue.iter().map(wait_for).min()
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

    fn missing(age: Duration) -> Missing {
        Missing {
            clip: PathBuf::from("clip.mp4"),
            modified: SystemTime::now() - age,
            pictures: Thumbnails::new(std::path::Path::new("nowhere"), 1, 1),
        }
    }

    #[test]
    fn a_new_clip_gets_its_turn_once_it_is_old_enough() {
        assert_eq!(wait_for(&missing(LEAVE_NEW_CLIPS_FOR * 2)), Duration::ZERO);
        let new = missing(Duration::from_secs(20));
        let wait = next_try(&[new, missing(Duration::ZERO)]).unwrap();
        assert!(wait <= Duration::from_secs(100) && wait > Duration::from_secs(95));
        assert_eq!(next_try(&[]), None);
    }

    #[test]
    fn a_clip_from_the_future_does_not_wait() {
        let mut clip = missing(Duration::ZERO);
        clip.modified = SystemTime::now() + Duration::from_secs(86_400);
        assert_eq!(wait_for(&clip), Duration::ZERO);
    }
}
