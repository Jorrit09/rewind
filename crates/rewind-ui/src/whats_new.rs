use std::rc::Rc;

use rewind_core::{paths, whats_new};
use slint::VecModel;

use crate::ui::{App, ChangeEntry};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// Shows what changed the first time the app opens after an update. The onboarding goes
/// first; the changes then wait for the next start.
pub fn start(app: &App) {
    if app.get_onboarding_shown() {
        return;
    }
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
    app.set_app_version(VERSION.into());
    app.set_changes(Rc::new(changes).into());
    app.set_whats_new_shown(true);
}
