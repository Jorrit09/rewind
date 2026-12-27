use rewind_core::{config, paths};

use crate::graphics;
use crate::ui::App;

/// Without a hotkey no clip can be saved, so the app first asks for one. A settings file
/// with a mistake may well have a hotkey. A PC that cannot record needs none.
pub fn start(app: &App) {
    let config = config::load(&paths::config_file());
    let shown = config.is_ok_and(|config| config.hotkey.is_none());
    if shown {
        graphics::show(app, graphics::unsupported().as_ref());
    }
    app.set_onboarding_shown(shown);
}
