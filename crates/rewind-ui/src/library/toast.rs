use std::path::Path;

use slint::{Image, SharedString, Weak};

use crate::ui::{App, ToastInfo, ToastKind};

pub fn trashed(app: &App, clip: SharedString, title: SharedString, poster: Image) {
    show(
        app,
        ToastInfo {
            kind: ToastKind::Trashed,
            clip,
            title,
            poster,
            seconds: 0.0,
        },
    );
}

/// Says from another thread that something did not work out for a clip.
pub fn failed(app: &Weak<App>, kind: ToastKind, clip: &Path) {
    let title = clip.file_stem().unwrap_or_default().to_string_lossy();
    let title = SharedString::from(title.as_ref());
    let clip = SharedString::from(clip.to_string_lossy().as_ref());
    let _ = app.upgrade_in_event_loop(move |app| {
        show(
            &app,
            ToastInfo {
                kind,
                clip,
                title,
                poster: Image::default(),
                seconds: 0.0,
            },
        );
    });
}

pub fn show(app: &App, info: ToastInfo) {
    app.set_toast(info);
    app.set_toast_shown(true);
}
