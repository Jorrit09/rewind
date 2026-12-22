use std::path::{Path, PathBuf};

use rewind_core::autostart::BACKGROUND_ARG;

const START_DELAY: &str = "PT10S";

/// The Task Scheduler definition: start `program` when `user` signs in, with the
/// highest rights the user has, without a time limit and at normal priority.
pub fn definition(program: &Path, user: &str) -> String {
    let program = escape(&program.to_string_lossy());
    let user = escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts Rewind when you sign in.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>{START_DELAY}</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{program}</Command>
      <Arguments>{BACKGROUND_ARG}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The program a task definition starts.
pub fn command(definition: &str) -> Option<PathBuf> {
    let start = definition.find("<Command>")? + "<Command>".len();
    let end = start + definition[start..].find("</Command>")?;
    let command = unescape(definition[start..end].trim());
    let command = command.trim_matches('"');
    (!command.is_empty()).then(|| PathBuf::from(command))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_the_program_it_writes() {
        for program in [
            r"C:\Users\Jorrit\AppData\Local\Rewind.App\Rewind.exe",
            r"C:\Users\Tom & Jerry\AppData\Local\Rewind.App\Rewind.exe",
            r"C:\Users\<odd> 'name'\Rewind.exe",
        ] {
            let xml = definition(Path::new(program), r"PC\Tom & Jerry");
            assert_eq!(command(&xml).as_deref(), Some(Path::new(program)));
            assert!(xml.contains(r"<UserId>PC\Tom &amp; Jerry</UserId>"));
        }
    }

    #[test]
    fn starts_elevated_at_sign_in_without_a_time_limit() {
        let xml = definition(Path::new(r"C:\Rewind.exe"), r"PC\A");
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<Arguments>--background</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
    }

    #[test]
    fn reads_quoted_commands_and_ignores_broken_output() {
        let quoted = "<Exec>\r\n  <Command>\"C:\\A B\\Rewind.exe\"</Command>";
        assert_eq!(command(quoted), Some(PathBuf::from(r"C:\A B\Rewind.exe")));
        assert_eq!(
            command("ERROR: The system cannot find the file specified."),
            None
        );
        assert_eq!(command("<Command></Command>"), None);
        assert_eq!(command("<Command>C:\\x"), None);
    }
}
