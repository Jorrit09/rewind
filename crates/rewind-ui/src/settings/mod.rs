mod hotkey;
mod programs;
mod state;

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rewind_core::config::{self, BUFFER_SECONDS, Config, FIXED_FPS, Fps};
use rewind_core::monitor::MonitorChoice;
use rewind_core::paths;
use rewind_platform_windows::{Program, open_folder, open_link, open_settings_file};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Weak};

use crate::ui::{App, Preferences, ProgramList};
use hotkey::HotkeyChoice;
use programs::OpenPrograms;
use state::State;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE_CODE: &str = env!("CARGO_PKG_REPOSITORY");
const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
/// How often monitors, microphones and the file are read while the settings are open.
const REFRESH_EVERY: Duration = Duration::from_secs(2);

enum Request {
    Open,
    Close,
    Refresh,
    Listen { keep: bool },
    StopListening,
    Focused(bool),
    Pressed(rewind_core::platform::KeyPress),
    FollowGame,
    ChooseMonitor(usize),
    ChooseMicrophone(Option<usize>),
    ListPrograms,
    AddProgram(ProgramList, String),
    PickedProgram(ProgramList, Program),
    Change(Box<dyn FnOnce(&mut Config) + Send>),
}

/// Lets the settings window know that the recorder changed.
#[derive(Clone)]
pub struct SettingsLink(Sender<Request>);

impl SettingsLink {
    pub fn recorder_changed(&self) {
        let _ = self.0.send(Request::Refresh);
    }
}

/// Shows the settings in the app and writes changes to the settings file, which the
/// recorder follows by itself.
pub fn start(app: &App) -> SettingsLink {
    let (requests, received) = mpsc::channel();
    let link = SettingsLink(requests.clone());
    connect(app, &requests);
    let app = app.as_weak();
    let spawned = thread::Builder::new()
        .name("settings".to_owned())
        .spawn(move || run(&app, &paths::config_file(), &received, &requests));
    if let Err(error) = spawned {
        tracing::error!("cannot start the settings thread: {error}");
    }
    link
}

fn connect(app: &App, requests: &Sender<Request>) {
    let send = |request: fn() -> Request| {
        let requests = requests.clone();
        move || {
            let _ = requests.send(request());
        }
    };
    app.on_settings_opened(send(|| Request::Open));
    app.on_settings_closed(send(|| Request::Close));
    app.window().on_winit_window_event({
        let requests = requests.clone();
        move |_, event| {
            if let WindowEvent::Focused(focused) = event {
                let _ = requests.send(Request::Focused(*focused));
            }
            EventResult::Propagate
        }
    });

    let settings = app.global::<Preferences>();
    settings.set_version(VERSION.into());
    settings.set_min_seconds(signed(*BUFFER_SECONDS.start()));
    settings.set_max_seconds(signed(*BUFFER_SECONDS.end()));
    settings.set_min_fps(signed(*FIXED_FPS.start()));
    settings.set_max_fps(signed(*FIXED_FPS.end()));
    settings.on_listen(send(|| Request::Listen { keep: false }));
    settings.on_keep_listening(send(|| Request::Listen { keep: true }));
    settings.on_stop_listening(send(|| Request::StopListening));
    settings.on_follow_game(send(|| Request::FollowGame));
    settings.on_choose_monitor({
        let requests = requests.clone();
        move |index| {
            if let Ok(index) = usize::try_from(index) {
                let _ = requests.send(Request::ChooseMonitor(index));
            }
        }
    });
    settings.on_choose_microphone({
        let requests = requests.clone();
        move |index| {
            let _ = requests.send(Request::ChooseMicrophone(usize::try_from(index).ok()));
        }
    });
    settings.on_set_clip_seconds(changes(requests, |config, seconds: i32| {
        config.buffer_seconds = unsigned(seconds);
    }));
    settings.on_set_fps(changes(requests, |config, fps: i32| {
        config.fps = match unsigned(fps) {
            0 => Fps::Monitor,
            fps => Fps::Fixed(fps),
        };
    }));
    settings.on_set_microphone(changes(requests, |config, on| config.microphone = on));
    settings.on_set_shrink_clips(changes(requests, |config, on| config.shrink_clips = on));
    settings.on_list_programs(send(|| Request::ListPrograms));
    settings.on_add_program({
        let requests = requests.clone();
        move |list, exe| {
            let _ = requests.send(Request::AddProgram(list, exe.into()));
        }
    });
    settings.on_pick_program({
        let requests = requests.clone();
        move |list| programs::pick(list, &requests)
    });
    let remove = changes(requests, |config, (list, exe): (ProgramList, String)| {
        programs::remove(config, list, &exe);
    });
    settings.on_remove_program(move |list, exe| remove((list, exe.into())));
    let rename = changes(requests, |config, (exe, name): (String, String)| {
        if !name.trim().is_empty() {
            config.add_game(&exe, &name);
        }
    });
    settings.on_rename_game(move |exe, name| rename((exe.into(), name.into())));
    settings.on_set_autostart(changes(requests, |config, on| config.autostart = on));
    settings.on_set_run_as_admin(changes(requests, |config, on| config.run_as_admin = on));
    settings.on_set_automatic_updates(changes(requests, |config, on| {
        config.check_for_updates = on;
    }));

    settings.on_open_settings_file(|| report(open_settings_file(&paths::config_file())));
    settings.on_open_logs(|| report(open_folder(&paths::logs_dir())));
    settings.on_open_source_code(|| report(open_link(SOURCE_CODE)));
    settings.on_open_release_notes(|| report(open_link(RELEASES)));
}

fn changes<T: Send + 'static>(
    requests: &Sender<Request>,
    apply: fn(&mut Config, T),
) -> impl Fn(T) + 'static {
    let requests = requests.clone();
    move |value| {
        let _ = requests.send(Request::Change(Box::new(move |config| {
            apply(config, value);
        })));
    }
}

fn report<E: std::fmt::Display>(result: Result<(), E>) {
    if let Err(error) = result {
        tracing::warn!("{error}");
    }
}

fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn unsigned(value: i32) -> u32 {
    u32::try_from(value).unwrap_or_default()
}

fn run(app: &Weak<App>, file: &Path, requests: &Receiver<Request>, own_requests: &Sender<Request>) {
    let mut open = false;
    let first = State::read(file);
    first.show(app);
    let mut shown = Some(first);
    let mut choice = HotkeyChoice::default();
    let mut open_programs = OpenPrograms::default();
    loop {
        let request = if open {
            match requests.recv_timeout(REFRESH_EVERY) {
                Ok(request) => request,
                Err(RecvTimeoutError::Timeout) => Request::Refresh,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match requests.recv() {
                Ok(request) => request,
                Err(_) => return,
            }
        };
        let monitors = shown.as_ref().map_or(&[][..], |state| &state.monitors);
        let microphones = shown.as_ref().map_or(&[][..], |state| &state.microphones);
        match request {
            Request::Open => open = true,
            Request::Close => {
                open = false;
                choice.stop();
            }
            Request::Refresh => {}
            Request::Listen { keep } if open => choice.start(own_requests, keep),
            Request::Listen { .. } => {}
            Request::StopListening => choice.stop(),
            Request::Focused(true) => choice.resume(own_requests),
            Request::Focused(false) => choice.pause(),
            Request::Pressed(press) => {
                let current = shown.as_ref().and_then(|state| state.config.hotkey);
                if let Some(hotkey) = choice.take(press, current) {
                    change(file, |config| config.hotkey = Some(hotkey));
                }
            }
            Request::FollowGame => {
                change(file, |config| config.monitor = MonitorChoice::Automatic);
            }
            Request::ChooseMonitor(index) => {
                if let Some(chosen) = state::choice_for(monitors, index) {
                    change(file, |config| config.monitor = chosen);
                }
            }
            Request::ChooseMicrophone(None) => change(file, |config| {
                config.microphone_device = None;
            }),
            Request::ChooseMicrophone(Some(index)) => {
                if let Some(id) = microphones.get(index).map(|m| m.id.clone()) {
                    change(file, |config| config.microphone_device = Some(id));
                }
            }
            Request::ListPrograms => open_programs.show(app),
            Request::AddProgram(list, exe) => {
                if let Some(program) = open_programs.find(&exe) {
                    change(file, |config| programs::add(config, list, &program));
                }
            }
            Request::PickedProgram(list, program) => {
                change(file, |config| programs::add(config, list, &program));
            }
            Request::Change(apply) => change(file, apply),
        }
        if !open {
            choice.show(app);
            continue;
        }
        let state = State::read(file);
        if shown.as_ref() != Some(&state) {
            state.show(app);
            shown = Some(state);
        }
        choice.show(app);
    }
}

fn change(file: &Path, apply: impl FnOnce(&mut Config)) {
    if let Err(error) = config::change(file, apply) {
        tracing::warn!("cannot change the settings: {error}");
    }
}
