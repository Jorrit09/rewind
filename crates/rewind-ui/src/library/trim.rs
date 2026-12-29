use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use rewind_core::paths;
use rewind_core::thumbnail::Thumbnails;
use rewind_core::unfinished::trimming_path;
use rewind_library::{Library, copy_times, place_next_to};
use rewind_media::{TrimError, make_thumbnails};
use slint::{ComponentHandle, Image, Weak};

use super::trash::Trash;
use super::{Request, toast};
use crate::grid::{Decoded, decode};
use crate::ui::{App, Playback, ToastInfo, ToastKind};

const TRIM_THREAD: &str = "trim";
/// The one that waits and the one that starts parts.
const IDLE_TRIMS: usize = 2;
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// Counts the parts that are being saved, by how often it is cloned.
#[derive(Clone, Default)]
pub struct Trims(Arc<()>);

impl Trims {
    /// Waits until all parts are saved, once the app no longer starts new ones.
    pub fn wait(&self, at_most: Duration) {
        let started = Instant::now();
        while Arc::strong_count(&self.0) > IDLE_TRIMS && started.elapsed() < at_most {
            thread::sleep(LOOK_EVERY);
        }
    }
}

/// A part of a clip that is ready to take its place among the clips.
pub struct Trimmed {
    part: Part,
    file: PathBuf,
    poster: Decoded,
    stop: Arc<AtomicBool>,
    _busy: Trims,
}

#[derive(Clone)]
struct Part {
    clip: PathBuf,
    from: f32,
    to: f32,
    replace: bool,
}

pub fn connect(app: &App, requests: Sender<Request>, trims: Trims) {
    let running = std::rc::Rc::new(RefCell::new(Arc::new(AtomicBool::new(false))));
    let playback = app.global::<Playback>();
    playback.on_stop_saving({
        let running = running.clone();
        move || running.borrow().store(true, Ordering::Relaxed)
    });
    let app = app.as_weak();
    playback.on_save_part(move |replace| {
        let Some(playback_app) = app.upgrade() else {
            return;
        };
        let playback = playback_app.global::<Playback>();
        let part = Part {
            clip: PathBuf::from(playback.get_clip().path.as_str()),
            from: playback.get_trim_start(),
            to: playback.get_trim_end(),
            replace,
        };
        let stop = Arc::new(AtomicBool::new(false));
        running.replace(stop.clone());
        let started = thread::Builder::new().name(TRIM_THREAD.to_owned()).spawn({
            let (app, requests, part) = (app.clone(), requests.clone(), part.clone());
            let busy = trims.clone();
            move || save(&app, &requests, part, stop, busy)
        });
        match started {
            Ok(_) => playback.set_saving(true),
            Err(error) => {
                tracing::error!("cannot start the trim thread: {error}");
                toast::failed(&app, ToastKind::TrimFailed, &part.clip);
            }
        }
    });
}

fn save(
    app: &Weak<App>,
    requests: &Sender<Request>,
    part: Part,
    stop: Arc<AtomicBool>,
    busy: Trims,
) {
    let started = Instant::now();
    let file = trimming_path(&part.clip);
    let (from, to) = (f64::from(part.from), f64::from(part.to));
    let written =
        std::panic::catch_unwind(|| rewind_media::trim(&part.clip, &file, from, to, &stop));
    match written {
        Ok(Ok(())) => {
            tracing::info!(clip = %part.clip.display(), from, to, took = ?started.elapsed(), "trimmed a clip");
            let poster = prepare(&part.clip, &file);
            let _ = requests.send(Request::Trimmed(Trimmed {
                part,
                file,
                poster,
                stop,
                _busy: busy,
            }));
        }
        Ok(Err(TrimError::Stopped)) => ended(app, false),
        Ok(Err(error)) => {
            tracing::warn!(clip = %part.clip.display(), "cannot trim the clip: {error}");
            failed(app, &part.clip);
        }
        Err(_) => {
            tracing::error!(clip = %part.clip.display(), "trimming the clip crashed");
            let _ = fs::remove_file(&file);
            failed(app, &part.clip);
        }
    }
}

/// Gives the part the day of its clip and makes its pictures, which are named after both.
fn prepare(clip: &Path, file: &Path) -> Decoded {
    if let Err(error) = copy_times(clip, file) {
        tracing::warn!(clip = %clip.display(), "the part does not get the time of its clip: {error}");
    }
    let pictures = Thumbnails::of_clip(&paths::thumbnails_dir(), file)
        .inspect_err(|error| tracing::warn!("cannot read the part: {error}"))
        .ok()?;
    if let Err(error) = make_thumbnails(file, &pictures) {
        tracing::warn!(clip = %clip.display(), "cannot make the pictures of the part: {error}");
    }
    decode(&pictures.poster)
}

/// Makes the part a clip next to the original or in its place. On the library thread, so no
/// other change to the clips comes in between.
pub fn place(app: &Weak<App>, library: Option<&Library>, trash: &mut Trash, trimmed: Trimmed) {
    let Trimmed {
        part,
        file,
        poster,
        stop,
        _busy,
    } = trimmed;
    if stop.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&file);
        ended(app, false);
        return;
    }
    let placed = if part.replace {
        trash
            .replace(library, &part.clip, &file)
            .map(|()| part.clip.clone())
    } else if library.is_some_and(|library| part.clip.starts_with(library.root())) {
        place_next_to(&part.clip, &file)
    } else {
        Err(io::Error::other("the clips folder changed"))
    };
    match placed {
        Ok(clip) => {
            ended(app, true);
            if part.replace {
                file_changed(app, &clip);
            }
            let kind = if part.replace {
                ToastKind::Trimmed
            } else {
                ToastKind::Saved
            };
            saved(app, kind, &clip, part.to - part.from, poster);
        }
        Err(error) => {
            tracing::warn!(clip = %part.clip.display(), "cannot save the part: {error}");
            let _ = fs::remove_file(&file);
            failed(app, &part.clip);
        }
    }
}

fn saved(app: &Weak<App>, kind: ToastKind, clip: &Path, seconds: f32, poster: Decoded) {
    let title = clip.file_stem().unwrap_or_default().to_string_lossy();
    let title = title.as_ref().into();
    let clip = clip.to_string_lossy().as_ref().into();
    let _ = app.upgrade_in_event_loop(move |app| {
        let poster = poster.map_or_else(Image::default, Image::from_rgb8);
        toast::show(
            &app,
            ToastInfo {
                kind,
                clip,
                title,
                poster,
                seconds,
            },
        );
    });
}

fn failed(app: &Weak<App>, clip: &Path) {
    ended(app, false);
    toast::failed(app, ToastKind::TrimFailed, clip);
}

fn ended(app: &Weak<App>, saved: bool) {
    let _ =
        app.upgrade_in_event_loop(move |app| app.global::<Playback>().invoke_saving_ended(saved));
}

/// Has the player open a clip again when it plays the file that was there before.
pub fn file_changed(app: &Weak<App>, clip: &Path) {
    let clip = clip.to_string_lossy().as_ref().into();
    let _ =
        app.upgrade_in_event_loop(move |app| app.global::<Playback>().invoke_file_changed(clip));
}
