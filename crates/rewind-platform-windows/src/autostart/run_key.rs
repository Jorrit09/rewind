use std::path::{Path, PathBuf};

use rewind_core::autostart::BACKGROUND_ARG;
use rewind_core::platform::Autostart;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::core::{PCWSTR, w};

use crate::registry;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Starts Rewind at sign-in from the user's own startup list, as most apps do. Needs no
/// admin rights, so the hotkey does not reach games that run as administrator.
pub struct StartupListAutostart {
    value: PCWSTR,
}

impl StartupListAutostart {
    pub fn new() -> Self {
        Self {
            value: w!("Rewind"),
        }
    }

    #[cfg(test)]
    fn named(value: PCWSTR) -> Self {
        Self { value }
    }
}

impl Default for StartupListAutostart {
    fn default() -> Self {
        Self::new()
    }
}

impl Autostart for StartupListAutostart {
    type Error = windows::core::Error;

    fn registered(&self) -> Result<Option<PathBuf>, Self::Error> {
        Ok(registry::read_string(HKEY_CURRENT_USER, RUN_KEY, self.value).map(|c| program(&c)))
    }

    fn register(&self, program: &Path) -> Result<(), Self::Error> {
        let command = format!("\"{}\" {BACKGROUND_ARG}", program.display());
        registry::write_string(HKEY_CURRENT_USER, RUN_KEY, self.value, &command)
    }

    fn unregister(&self) -> Result<(), Self::Error> {
        registry::delete_value(HKEY_CURRENT_USER, RUN_KEY, self.value)
    }
}

/// The program a startup command runs. A command from an older version lacks the argument
/// and keeps its quotes, so it matches no program and is written again.
fn program(command: &str) -> PathBuf {
    let command = command.trim();
    command.strip_suffix(BACKGROUND_ARG).map_or_else(
        || PathBuf::from(command),
        |program| PathBuf::from(program.trim().trim_matches('"')),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_without_the_argument_counts_as_outdated() {
        let path = Path::new(r"C:\A B\rewind.exe");
        assert_eq!(program(r#""C:\A B\rewind.exe" --background"#), path);
        assert_ne!(program(r#""C:\A B\rewind.exe""#), path);
    }

    #[test]
    fn registers_reads_back_and_unregisters() {
        let autostart = StartupListAutostart::named(w!("Rewind test entry"));
        let program = Path::new(r"C:\Users\Tom & Jerry\Rewind.App\current\rewind-recorder.exe");
        autostart.unregister().unwrap();
        assert_eq!(autostart.registered().unwrap(), None);
        autostart.register(program).unwrap();
        assert_eq!(autostart.registered().unwrap().as_deref(), Some(program));
        autostart.unregister().unwrap();
        assert_eq!(autostart.registered().unwrap(), None);
    }
}
