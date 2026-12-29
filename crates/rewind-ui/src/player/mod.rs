mod engine;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use rewind_media::{PlayerError, SoundTrack};
use slint::{ComponentHandle, GraphicsAPI, Image, RenderingState, Weak};

use crate::grid::{Card, Grid};
use crate::library::clips::with_grid;
use crate::ui::{App, ClipSound, Playback, PlayingClip};
use engine::{Engine, Started};

/// The clip that is open, and where it is in the list.
struct Current {
    clip: PathBuf,
    poster: PathBuf,
    place: usize,
    listed: bool,
}

impl Current {
    fn previous(&self) -> Option<usize> {
        self.place.checked_sub(1)
    }

    /// When the clip left the list, the one after it took its place.
    fn next(&self) -> usize {
        self.place + usize::from(self.listed)
    }
}

#[derive(Default)]
struct Session {
    engine: Option<Engine>,
    starting: Option<Receiver<Result<Started, PlayerError>>>,
    current: Option<Current>,
    speed: f32,
}

type Shared = Rc<RefCell<Session>>;

pub fn connect(app: &App) {
    let session = Shared::default();
    session.borrow_mut().speed = 1.0;
    let playback = app.global::<Playback>();
    let with = |act: fn(&App, &Shared)| {
        let (app, session) = (app.as_weak(), session.clone());
        move || {
            if let Some(app) = app.upgrade() {
                act(&app, &session);
            }
        }
    };
    playback.on_close(with(close));
    playback.on_list_changed(with(follow_list));
    playback.on_started(with(started));
    playback.on_toggle(with(toggle));
    playback.on_play({
        let (app, session) = (app.as_weak(), session.clone());
        move |clip| {
            let Some(app) = app.upgrade() else { return };
            let clip = PathBuf::from(clip.as_str());
            let card = with_grid(&app, |grid| {
                grid.place_of(&clip, Path::new(""))
                    .and_then(|place| grid.at_place(place).map(|card| (place, card)))
            });
            if let Some((place, card)) = card.flatten() {
                open(&app, &session, place, &card);
            }
        }
    });
    playback.on_open_other({
        let (app, session) = (app.as_weak(), session.clone());
        move |next| {
            let Some(app) = app.upgrade() else { return };
            let place = session.borrow().current.as_ref().and_then(|current| {
                if next {
                    Some(current.next())
                } else {
                    current.previous()
                }
            });
            let Some(place) = place else { return };
            if let Some(card) = with_grid(&app, |grid| grid.at_place(place)).flatten() {
                open(&app, &session, place, &card);
            }
        }
    });
    playback.on_seek({
        let (app, session) = (app.as_weak(), session.clone());
        move |at| go_to(&app, &session, at, false)
    });
    playback.on_scrub({
        let (app, session) = (app.as_weak(), session.clone());
        move |at| go_to(&app, &session, at, true)
    });
    playback.on_step({
        let session = session.clone();
        move |forward| {
            if let Some(engine) = &session.borrow().engine {
                if forward {
                    engine.player.step_forward();
                } else {
                    engine.player.step_back();
                }
            }
        }
    });
    playback.on_play_part({
        let session = session.clone();
        move |from, to| {
            if let Some(engine) = &session.borrow().engine {
                let part = (to > from).then(|| (f64::from(from), f64::from(to)));
                engine.player.set_range(part);
            }
        }
    });
    playback.on_file_changed({
        let (app, session) = (app.as_weak(), session.clone());
        move |clip| {
            if let Some(app) = app.upgrade() {
                open_again(&app, &session, Path::new(clip.as_str()));
            }
        }
    });
    playback.on_change_speed({
        let (app, session) = (app.as_weak(), session.clone());
        move |speed| {
            if let Some(app) = app.upgrade() {
                set_speed(&app, &session, speed);
            }
        }
    });
    playback.on_change_volume({
        let session = session.clone();
        move |track, volume| {
            if let Some(engine) = &session.borrow().engine {
                let track = match track {
                    ClipSound::Game => SoundTrack::Game,
                    ClipSound::Other => SoundTrack::Other,
                    ClipSound::Microphone => SoundTrack::Microphone,
                };
                engine.player.set_volume(track, volume);
            }
        }
    });
    let weak = app.as_weak();
    let notifier = move |state, api: &GraphicsAPI<'_>| {
        if let Some(app) = weak.upgrade() {
            render(&app, &session, state, api);
        }
    };
    if let Err(error) = app.window().set_rendering_notifier(notifier) {
        tracing::error!("cannot show clips in the window: {error}");
    }
}

fn open(app: &App, session: &Shared, place: usize, card: &Card) {
    let playback = app.global::<Playback>();
    let possible = {
        let session = &mut *session.borrow_mut();
        session.current = Some(Current {
            clip: card.clip.clone(),
            poster: card.poster.clone(),
            place,
            listed: true,
        });
        if let Some(engine) = &session.engine {
            engine.player.set_speed(f64::from(session.speed));
            engine.player.open(&card.clip, true);
        } else if session.starting.is_none() {
            session.starting = start(app);
        }
        session.engine.is_some() || session.starting.is_some()
    };
    playback.set_has_picture(false);
    playback.set_position(0.0);
    playback.set_duration(card.seconds);
    playback.set_playing(possible);
    playback.set_failed(!possible);
    playback.invoke_forget_part();
    playback.set_open(true);
    follow_list(app, session);
}

/// Makes the player in the background, as the window would stand still until it is there.
fn start(app: &App) -> Option<Receiver<Result<Started, PlayerError>>> {
    let (done, starting) = mpsc::channel();
    let app = app.as_weak();
    thread::Builder::new()
        .name("player start".to_owned())
        .spawn(move || {
            let _ = done.send(Started::start(&app));
            let _ = app.upgrade_in_event_loop(|app| app.global::<Playback>().invoke_started());
        })
        .inspect_err(|error| tracing::error!("cannot start the player: {error}"))
        .ok()
        .map(|_| starting)
}

/// Opens the clip that waits for the player.
fn started(app: &App, session: &Shared) {
    let session = &mut *session.borrow_mut();
    let Some(result) = session.starting.take().and_then(|made| made.recv().ok()) else {
        return;
    };
    let playback = app.global::<Playback>();
    let engine = match result {
        Ok(made) => session.engine.insert(Engine::new(made)),
        Err(error) => {
            tracing::error!("cannot play clips: {error}");
            playback.set_playing(false);
            playback.set_failed(session.current.is_some());
            return;
        }
    };
    for (track, volume) in [
        (SoundTrack::Game, playback.get_game_volume()),
        (SoundTrack::Other, playback.get_other_volume()),
        (SoundTrack::Microphone, playback.get_microphone_volume()),
    ] {
        engine.player.set_volume(track, volume);
    }
    engine.player.set_speed(f64::from(session.speed));
    if let Some(current) = &session.current {
        engine.player.open(&current.clip, playback.get_playing());
    }
}

/// Shows the new version of the open clip from its start, playing when it was.
fn open_again(app: &App, session: &Shared, clip: &Path) {
    let session = session.borrow();
    if session
        .current
        .as_ref()
        .is_none_or(|open| open.clip != clip)
    {
        return;
    }
    let playback = app.global::<Playback>();
    playback.invoke_forget_part();
    if let Some(engine) = &session.engine {
        engine.player.open(clip, playback.get_playing());
    }
}

fn close(app: &App, session: &Shared) {
    {
        let mut session = session.borrow_mut();
        session.current = None;
        if let Some(engine) = &mut session.engine {
            engine.player.close();
        }
    }
    let playback = app.global::<Playback>();
    playback.invoke_forget_part();
    playback.set_open(false);
    playback.set_playing(false);
    playback.set_has_picture(false);
    playback.set_picture(Image::default());
    set_speed(app, session, 1.0);
}

fn set_speed(app: &App, session: &Shared, speed: f32) {
    let mut session = session.borrow_mut();
    session.speed = speed;
    if let Some(engine) = &session.engine {
        engine.player.set_speed(f64::from(speed));
    }
    app.global::<Playback>().set_speed(speed);
}

fn toggle(app: &App, session: &Shared) {
    let session = session.borrow();
    if session.starting.is_some() {
        let playback = app.global::<Playback>();
        playback.set_playing(!playback.get_playing());
    }
    if let Some(engine) = &session.engine {
        let status = engine.player.status();
        if status.playing {
            engine.player.pause();
        } else if !status.failed {
            engine.player.play();
        }
    }
}

fn go_to(app: &Weak<App>, session: &Shared, at: f32, looking: bool) {
    let (Some(app), Some(engine)) = (app.upgrade(), &session.borrow().engine) else {
        return;
    };
    if looking {
        engine.player.scrub(f64::from(at));
    } else {
        engine.player.seek(f64::from(at));
    }
    app.global::<Playback>().set_position(at);
}

/// Shows what the list says about the open clip, which may have been changed or taken out.
fn follow_list(app: &App, session: &Shared) {
    let mut session = session.borrow_mut();
    let Some(current) = &mut session.current else {
        return;
    };
    let clip = with_grid(app, |grid| {
        let place = grid.place_of(&current.clip, &current.poster);
        current.listed = place.is_some();
        current.place = place.unwrap_or(current.place);
        let card = grid.card_of(&current.clip, &current.poster)?;
        current.clip.clone_from(&card.clip);
        current.poster.clone_from(&card.poster);
        Some(playing_clip(grid, &card))
    });
    let playback = app.global::<Playback>();
    let mut clip = clip.flatten().unwrap_or_else(|| playback.get_clip());
    clip.has_previous = current.previous().is_some();
    clip.has_next = with_grid(app, |grid| grid.at_place(current.next()).is_some()) == Some(true);
    playback.set_clip(clip);
}

fn playing_clip(grid: &Grid, card: &Card) -> PlayingClip {
    let (kind, date) = grid.day_of(card);
    PlayingClip {
        path: card.clip.to_string_lossy().as_ref().into(),
        title: card.title.clone(),
        kind,
        day: date.map_or(0, |d| i32::from(d.day)),
        month: date.map_or(0, |d| i32::from(d.month)),
        year: date.map_or(0, |d| i32::from(d.year)),
        details: card.details.clone(),
        place: card.details_without_size.clone(),
        duration: card.duration.clone(),
        favorite: card.favorite,
        poster: grid.picture(&card.poster),
        strip: grid.picture(&card.strip),
        has_previous: false,
        has_next: false,
    }
}

fn render(app: &App, session: &Shared, state: RenderingState, api: &GraphicsAPI<'_>) {
    let mut session = session.borrow_mut();
    let open = session.current.is_some();
    let Some(engine) = &mut session.engine else {
        return;
    };
    let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
        return;
    };
    match state {
        RenderingState::BeforeRendering if engine.is_lost() => {
            tracing::warn!("the graphics driver restarted");
            engine.drop_screen();
            session.engine = None;
            if open {
                let playback = app.global::<Playback>();
                playback.set_playing(false);
                playback.set_failed(true);
                app.window().request_redraw();
            }
        }
        RenderingState::BeforeRendering if !open => engine.clear(),
        RenderingState::BeforeRendering => {
            let playback = app.global::<Playback>();
            let scale = app.window().scale_factor();
            let pixels = |length: f32| (length * scale).round().max(1.0) as u32;
            let size = (
                pixels(playback.get_view_width()),
                pixels(playback.get_view_height()),
            );
            let status = engine.player.status();
            let failed = match engine.draw(*get_proc_address, size) {
                Ok(Some(picture)) => {
                    // It is the same texture every time, so without this Slint sees no change.
                    playback.set_picture(Image::default());
                    playback.set_picture(picture);
                    playback.set_has_picture(true);
                    false
                }
                Ok(None) => false,
                Err(error) => {
                    tracing::warn!("cannot show the clip: {error}");
                    true
                }
            };
            let failed_before = playback.get_failed();
            show_status(&playback, &status, failed);
            if playback.get_failed() != failed_before {
                // What is new in the window for this only shows from the next time it is drawn.
                app.window().request_redraw();
            }
            if status.playing {
                engine.keep_awake();
            }
            if failed {
                engine.drop_screen();
                session.engine = None;
            }
        }
        RenderingState::AfterRendering => engine.plan_next_draw(app),
        RenderingState::RenderingTeardown => engine.drop_screen(),
        _ => {}
    }
}

const USUAL_ASPECT: f32 = 16.0 / 9.0;

fn show_status(playback: &Playback<'_>, status: &rewind_media::Status, failed: bool) {
    if status.aspect > 0.0 {
        playback.set_aspect(status.aspect);
        playback.set_duration(status.duration as f32);
        playback.set_position(status.position as f32);
    } else if status.failed || failed {
        // Not the shape of the clip before, that may be too narrow for the message.
        playback.set_aspect(USUAL_ASPECT);
    }
    playback.set_playing(status.playing && !failed);
    playback.set_failed(status.failed || failed);
    let has = |track| status.sounds[track as usize];
    playback.set_has_game(has(SoundTrack::Game));
    playback.set_has_other(has(SoundTrack::Other));
    playback.set_has_microphone(has(SoundTrack::Microphone));
}
