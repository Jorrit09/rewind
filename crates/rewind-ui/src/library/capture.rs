use std::time::Duration;

use rewind_core::{config, paths};
use slint::{ModelRc, SharedString, VecModel};

use crate::grid::duration_text;
use crate::ui::{App, CaptureInfo};

/// How the user saves a clip, for the screen without clips.
#[derive(Clone, PartialEq)]
pub struct Capture {
    keys: Vec<String>,
    seconds: u32,
}

pub fn read() -> Capture {
    let (config, _) = config::load_or_default(&paths::config_file());
    Capture {
        keys: config
            .hotkey
            .map(|hotkey| hotkey.names())
            .unwrap_or_default(),
        seconds: config.buffer_seconds,
    }
}

pub fn show(app: &App, capture: &Capture) {
    let keys: VecModel<SharedString> = capture.keys.iter().map(SharedString::from).collect();
    app.set_capture(CaptureInfo {
        keys: ModelRc::new(keys),
        hotkey: capture.keys.join(" + ").into(),
        seconds: i32::try_from(capture.seconds).unwrap_or(i32::MAX),
        duration: duration_text(Duration::from_secs(capture.seconds.into())).into(),
    });
}
