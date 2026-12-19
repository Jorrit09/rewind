use std::path::{Path, PathBuf};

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
        Ok(
            registry::read_string(HKEY_CURRENT_USER, RUN_KEY, self.value)
                .map(|command| PathBuf::from(command.trim().trim_matches('"'))),
        )
    }

    fn register(&self, program: &Path) -> Result<(), Self::Error> {
        let command = format!("\"{}\"", program.display());
        registry::write_string(HKEY_CURRENT_USER, RUN_KEY, self.value, &command)
    }

    fn unregister(&self) -> Result<(), Self::Error> {
        registry::delete_value(HKEY_CURRENT_USER, RUN_KEY, self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
