use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;

use rewind_core::config::Config;
use rewind_core::games::{exe_key, name_from_exe};
use rewind_core::naming::safe_name;
use rewind_core::paths;
use rewind_media::save_icon;
use rewind_platform_windows::{IconImage, Program, exe_icon, open_programs, pick_program};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak,
};

use super::Request;
use crate::format::letter;
use crate::ui::{App, Preferences, ProgramEntry, ProgramList};

const ICON_SIZE: u16 = 64;
const PROGRAM_EXTENSION: &str = "exe";

/// The programs that were open when the user last asked for them.
#[derive(Default)]
pub struct OpenPrograms(Vec<Program>);

impl OpenPrograms {
    pub fn show(&mut self, app: &Weak<App>) {
        let programs = open_programs();
        if programs == self.0 {
            return;
        }
        self.0 = programs;
        let entries: Vec<_> = self
            .0
            .iter()
            .map(|program| {
                let icon = exe_icon(&program.exe, ICON_SIZE).and_then(pixels);
                (file_name(&program.exe), program.name.clone(), icon)
            })
            .collect();
        let _ = app.upgrade_in_event_loop(move |app| {
            let entries: VecModel<ProgramEntry> = entries
                .into_iter()
                .map(|(exe, name, icon)| {
                    entry(&exe, &name, icon.map(Image::from_rgba8).unwrap_or_default())
                })
                .collect();
            app.global::<Preferences>()
                .set_open_programs(ModelRc::new(entries));
        });
    }

    pub fn find(&self, exe: &str) -> Option<Program> {
        self.0
            .iter()
            .find(|program| file_name(&program.exe) == exe)
            .cloned()
    }
}

/// Asks for a program file on its own thread, as the question waits for the user.
pub fn pick(list: ProgramList, requests: &Sender<Request>) {
    let requests = requests.clone();
    let spawned = thread::Builder::new()
        .name("program-picker".to_owned())
        .spawn(move || match pick_program() {
            Ok(Some(exe)) if is_program(&exe) => {
                let _ = requests.send(Request::PickedProgram(list, Program::new(exe)));
            }
            Ok(Some(file)) => tracing::warn!(file = %file.display(), "that is not a program"),
            Ok(None) => {}
            Err(error) => tracing::warn!("cannot let a program be chosen: {error}"),
        });
    if let Err(error) = spawned {
        tracing::warn!("cannot let a program be chosen: {error}");
    }
}

pub fn add(config: &mut Config, list: ProgramList, program: &Program) {
    let exe = file_name(&program.exe);
    keep_icon(&program.exe, &exe);
    match list {
        ProgramList::Games => config.add_game(&exe, &program.name),
        ProgramList::Ignored => config.add_ignored_app(&exe),
    }
}

pub fn remove(config: &mut Config, list: ProgramList, exe: &str) {
    match list {
        ProgramList::Games => config.remove_game(exe),
        ProgramList::Ignored => config.remove_ignored_app(exe),
    }
    let _ = std::fs::remove_file(icon_file(exe));
}

/// The games in the settings, with their own icon or the one of their clips.
pub fn games(config: &Config) -> ModelRc<ProgramEntry> {
    let entries = config.games.iter().map(|(exe, name)| {
        let clips_icon = paths::game_icon_file(&safe_name(name));
        entry(exe, name, icon(&[icon_file(exe), clips_icon]))
    });
    ModelRc::new(entries.collect::<VecModel<_>>())
}

pub fn ignored(config: &Config) -> ModelRc<ProgramEntry> {
    let entries = config.ignored_apps.iter().map(|exe| {
        entry(
            exe,
            &capitalized(&name_from_exe(exe)),
            icon(&[icon_file(exe)]),
        )
    });
    ModelRc::new(entries.collect::<VecModel<_>>())
}

/// Program files often have a name in lower case, like `chrome.exe`.
fn capitalized(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn entry(exe: &str, name: &str, icon: Image) -> ProgramEntry {
    ProgramEntry {
        exe: exe.into(),
        name: name.into(),
        letter: SharedString::from(letter(name)),
        icon,
    }
}

fn icon(files: &[PathBuf]) -> Image {
    files
        .iter()
        .find(|file| file.is_file())
        .and_then(|file| Image::load_from_path(file).ok())
        .unwrap_or_default()
}

fn icon_file(exe: &str) -> PathBuf {
    paths::game_icon_file(&exe_key(exe))
}

fn keep_icon(program: &Path, exe: &str) {
    if let Some(icon) = exe_icon(program, ICON_SIZE)
        && let Err(error) = save_icon(&icon_file(exe), icon.width, icon.height, &icon.rgba)
    {
        tracing::debug!(exe, "cannot keep the program's icon: {error}");
    }
}

fn pixels(icon: IconImage) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let expected = usize::try_from(icon.width * icon.height * 4).ok()?;
    (icon.rgba.len() == expected)
        .then(|| SharedPixelBuffer::clone_from_slice(&icon.rgba, icon.width, icon.height))
}

fn file_name(exe: &Path) -> String {
    exe.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn is_program(file: &Path) -> bool {
    file.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(PROGRAM_EXTENSION))
}
