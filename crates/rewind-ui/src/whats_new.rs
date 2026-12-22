use std::rc::Rc;

use rewind_core::{paths, whats_new};
use rewind_platform_windows::open_link;
use slint::VecModel;

use crate::ui::{App, ChangeEntry};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");
const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

/// Shows what changed the first time the app opens after an update.
pub fn start(app: &App) {
    let changes = whats_new::take_unseen(&paths::seen_version_file(), CHANGELOG, VERSION)
        .inspect_err(|error| tracing::warn!("cannot remember the shown version: {error}"));
    let Ok(Some(changes)) = changes else {
        return;
    };
    let changes: VecModel<ChangeEntry> = changes
        .into_iter()
        .map(|change| ChangeEntry {
            title: change.title.into(),
            text: change.text.into(),
        })
        .collect();
    app.on_open_release_notes(|| {
        if let Err(error) = open_link(RELEASES) {
            tracing::warn!("cannot open the release notes: {error}");
        }
    });
    app.set_app_version(VERSION.into());
    app.set_changes(Rc::new(changes).into());
    app.set_whats_new_shown(true);
}
