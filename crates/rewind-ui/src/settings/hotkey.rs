use std::sync::mpsc::Sender;

use rewind_core::hotkey::Hotkey;
use rewind_core::platform::{Hotkeys, KeyPress};
use rewind_platform_windows::{KeyListener, WinHotkeys};
use slint::{ComponentHandle, Weak};

use super::Request;
use crate::ui::{App, HotkeyProblem, Preferences};

/// The moment between asking for a new hotkey and pressing one that works.
#[derive(Default)]
pub struct HotkeyChoice {
    listener: Option<KeyListener>,
    /// Goes on after a hotkey was chosen, so another press changes it.
    keep: bool,
    problem: Option<Problem>,
    shown: Option<(bool, Option<Problem>)>,
}

#[derive(Debug, Clone, PartialEq)]
enum Problem {
    Taken(String),
    NeedsModifier(String),
    Unusable,
}

impl HotkeyChoice {
    pub fn start(&mut self, requests: &Sender<Request>, keep: bool) {
        self.keep = keep;
        self.problem = None;
        self.listen(requests);
    }

    fn listen(&mut self, requests: &Sender<Request>) {
        let requests = requests.clone();
        self.listener = KeyListener::start(Box::new(move |press| {
            let _ = requests.send(Request::Pressed(press));
        }))
        .inspect_err(|error| tracing::warn!("cannot listen for a new hotkey: {error}"))
        .ok();
    }

    pub fn stop(&mut self) {
        self.keep = false;
        self.listener = None;
        self.problem = None;
    }

    /// While another window has the focus, no key is meant for this.
    pub fn pause(&mut self) {
        if self.keep {
            self.listener = None;
        } else {
            self.stop();
        }
    }

    pub fn resume(&mut self, requests: &Sender<Request>) {
        if self.keep && self.listener.is_none() {
            self.listen(requests);
        }
    }

    fn done(&mut self) {
        if self.keep {
            self.problem = None;
        } else {
            self.stop();
        }
    }

    /// The new hotkey, when one was pressed that is free and is not in use already.
    pub fn take(&mut self, press: KeyPress, current: Option<Hotkey>) -> Option<Hotkey> {
        self.listener.as_ref()?;
        self.problem = match press {
            KeyPress::Hotkey(hotkey) if Some(hotkey) == current || is_free(hotkey) => {
                self.done();
                return Some(hotkey);
            }
            KeyPress::Cancelled => {
                self.done();
                return None;
            }
            KeyPress::Hotkey(hotkey) => Some(Problem::Taken(hotkey.to_string())),
            KeyPress::NeedsModifier(key) => Some(Problem::NeedsModifier(key.to_string())),
            KeyPress::Unusable => Some(Problem::Unusable),
        };
        None
    }

    pub fn show(&mut self, app: &Weak<App>) {
        let now = (self.listener.is_some(), self.problem.clone());
        if self.shown.as_ref() == Some(&now) {
            return;
        }
        self.shown = Some(now.clone());
        let (listening, problem) = now;
        let (kind, key) = match problem {
            None => (HotkeyProblem::None, String::new()),
            Some(Problem::Taken(key)) => (HotkeyProblem::Taken, key),
            Some(Problem::NeedsModifier(key)) => (HotkeyProblem::NeedsModifier, key),
            Some(Problem::Unusable) => (HotkeyProblem::Unusable, String::new()),
        };
        let _ = app.upgrade_in_event_loop(move |app| {
            let settings = app.global::<Preferences>();
            settings.set_problem_key(key.into());
            settings.set_hotkey_problem(kind);
            settings.set_listening(listening);
        });
    }
}

/// A key alone is shared with other apps, so only combinations can be taken.
fn is_free(hotkey: Hotkey) -> bool {
    if hotkey.modifiers().is_empty() {
        return true;
    }
    WinHotkeys::start()
        .map_err(|error| error.to_string())
        .and_then(|mut hotkeys| {
            hotkeys
                .register(hotkey, Box::new(|| {}))
                .map_err(|error| error.to_string())
        })
        .inspect_err(|error| tracing::info!("{error}"))
        .is_ok()
}
