use std::path::Path;

use crate::crash::RESTARTS_ARG;
use crate::platform::Autostart;

/// Given at sign-in, when Rewind should record without opening the app.
pub const BACKGROUND_ARG: &str = "--background";
/// Given after an update that was started from the app, to open it again.
pub const OPEN_APP_ARG: &str = "--open-app";

/// Whether starting the recorder also opens the app, as from the Start menu. A start with
/// admin rights comes from the sign-in task, which older versions set up without an argument.
pub fn opens_app(args: impl IntoIterator<Item = String>, as_admin: bool) -> bool {
    let args: Vec<String> = args.into_iter().collect();
    let has = |wanted: &str| args.iter().any(|arg| arg == wanted);
    has(OPEN_APP_ARG) || !(as_admin || has(BACKGROUND_ARG) || has(RESTARTS_ARG))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Off,
    /// From the user's startup list, without admin rights.
    Normal,
    /// With admin rights, so the hotkey also reaches games that run as administrator.
    Admin,
}

impl StartMode {
    pub fn from_settings(autostart: bool, run_as_admin: bool) -> Self {
        match (autostart, run_as_admin) {
            (false, _) => Self::Off,
            (true, false) => Self::Normal,
            (true, true) => Self::Admin,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutostartChange {
    Registered,
    Unregistered,
    Unchanged,
    /// Autostart is wanted but missing or outdated, and asking for admin rights now
    /// would come out of nowhere for the user.
    Postponed,
}

/// Brings the sign-in task in line with the setting. `program` is the installed launcher,
/// `None` for a build that is not installed, which never touches the task. Asking for
/// admin rights only happens when `may_ask` is set: on the first start after installing
/// or right after the user changed the setting.
pub fn sync<A: Autostart>(
    autostart: &A,
    wanted: bool,
    program: Option<&Path>,
    may_ask: bool,
) -> Result<AutostartChange, A::Error> {
    let Some(program) = program else {
        return Ok(AutostartChange::Unchanged);
    };
    let registered = autostart.registered()?;
    let current = registered.as_deref().is_some_and(|p| same_path(p, program));
    match (wanted, registered.is_some()) {
        (true, _) if current => Ok(AutostartChange::Unchanged),
        (true, _) if !may_ask => Ok(AutostartChange::Postponed),
        (true, _) => autostart
            .register(program)
            .map(|()| AutostartChange::Registered),
        (false, true) if may_ask => autostart
            .unregister()
            .map(|()| AutostartChange::Unregistered),
        (false, _) => Ok(AutostartChange::Unchanged),
    }
}

/// Sets up the way Rewind starts at sign-in. The startup list never asks anything; the
/// admin way only asks when `may_ask` is set, and while it is not set up the startup
/// list stands in so Rewind still starts.
pub fn apply<N: Autostart, A: Autostart>(
    normal: &N,
    admin: &A,
    mode: StartMode,
    program: Option<&Path>,
    may_ask: bool,
) -> (
    Result<AutostartChange, A::Error>,
    Result<AutostartChange, N::Error>,
) {
    let wants_admin = mode == StartMode::Admin;
    let admin_change = sync(admin, wants_admin, program, may_ask);
    let admin_ready = wants_admin
        && matches!(
            admin_change,
            Ok(AutostartChange::Registered | AutostartChange::Unchanged)
        );
    let wants_normal = mode == StartMode::Normal || (wants_admin && !admin_ready);
    let normal_change = sync(normal, wants_normal, program, true);
    (admin_change, normal_change)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn only_a_start_by_the_user_opens_the_app() {
        let opens =
            |args: &str, as_admin| opens_app(args.split_whitespace().map(str::to_owned), as_admin);
        assert!(opens("rewind.exe", false));
        assert!(!opens("rewind.exe", true));
        assert!(!opens("rewind.exe --background", false));
        assert!(!opens("rewind.exe --restarts 1", false));
        assert!(opens("rewind.exe --open-app", true));
        assert!(opens("rewind.exe --background --open-app", false));
    }

    #[derive(Default)]
    struct FakeScheduler {
        task: RefCell<Option<PathBuf>>,
        refuse: bool,
        calls: RefCell<Vec<&'static str>>,
    }

    #[derive(Debug, thiserror::Error)]
    #[error("declined")]
    struct Declined;

    impl Autostart for FakeScheduler {
        type Error = Declined;

        fn registered(&self) -> Result<Option<PathBuf>, Declined> {
            Ok(self.task.borrow().clone())
        }

        fn register(&self, program: &Path) -> Result<(), Declined> {
            self.calls.borrow_mut().push("register");
            if self.refuse {
                return Err(Declined);
            }
            *self.task.borrow_mut() = Some(program.to_owned());
            Ok(())
        }

        fn unregister(&self) -> Result<(), Declined> {
            self.calls.borrow_mut().push("unregister");
            if self.refuse {
                return Err(Declined);
            }
            *self.task.borrow_mut() = None;
            Ok(())
        }
    }

    fn with_task(path: &str) -> FakeScheduler {
        FakeScheduler {
            task: RefCell::new(Some(PathBuf::from(path))),
            ..FakeScheduler::default()
        }
    }

    const LAUNCHER: &str = r"C:\Users\A\AppData\Local\Rewind.App\Rewind.exe";

    fn program() -> Option<&'static Path> {
        Some(Path::new(LAUNCHER))
    }

    #[test]
    fn the_startup_list_is_the_default_and_never_asks() {
        let (normal, admin) = (FakeScheduler::default(), FakeScheduler::default());
        let mode = StartMode::from_settings(true, false);
        let (a, n) = apply(&normal, &admin, mode, program(), false);
        assert_eq!(a.unwrap(), AutostartChange::Unchanged);
        assert_eq!(n.unwrap(), AutostartChange::Registered);
        assert!(admin.calls.borrow().is_empty());
    }

    #[test]
    fn admin_mode_replaces_the_startup_list() {
        let (normal, admin) = (with_task(LAUNCHER), FakeScheduler::default());
        let (a, n) = apply(&normal, &admin, StartMode::Admin, program(), true);
        assert_eq!(a.unwrap(), AutostartChange::Registered);
        assert_eq!(n.unwrap(), AutostartChange::Unregistered);
        assert!(normal.task.borrow().is_none());
    }

    #[test]
    fn a_declined_admin_prompt_keeps_the_startup_list() {
        let normal = FakeScheduler::default();
        let admin = FakeScheduler {
            refuse: true,
            ..FakeScheduler::default()
        };
        let (a, n) = apply(&normal, &admin, StartMode::Admin, program(), true);
        assert!(a.is_err());
        assert_eq!(n.unwrap(), AutostartChange::Registered);
        let (a, _) = apply(&normal, &admin, StartMode::Admin, program(), false);
        assert_eq!(a.unwrap(), AutostartChange::Postponed);
        assert!(normal.task.borrow().is_some());
    }

    #[test]
    fn turning_admin_off_goes_back_to_the_startup_list() {
        let (normal, admin) = (FakeScheduler::default(), with_task(LAUNCHER));
        let (a, n) = apply(&normal, &admin, StartMode::Normal, program(), true);
        assert_eq!(a.unwrap(), AutostartChange::Unregistered);
        assert_eq!(n.unwrap(), AutostartChange::Registered);
    }

    #[test]
    fn off_removes_the_startup_list_entry() {
        let (normal, admin) = (with_task(LAUNCHER), FakeScheduler::default());
        let (_, n) = apply(&normal, &admin, StartMode::Off, program(), false);
        assert_eq!(n.unwrap(), AutostartChange::Unregistered);
    }

    #[test]
    fn registers_on_the_first_start() {
        let scheduler = FakeScheduler::default();
        let change = sync(&scheduler, true, Some(Path::new(LAUNCHER)), true).unwrap();
        assert_eq!(change, AutostartChange::Registered);
        assert_eq!(
            scheduler.task.borrow().as_deref(),
            Some(Path::new(LAUNCHER))
        );
    }

    #[test]
    fn never_asks_on_an_ordinary_start() {
        let scheduler = FakeScheduler::default();
        let change = sync(&scheduler, true, Some(Path::new(LAUNCHER)), false).unwrap();
        assert_eq!(change, AutostartChange::Postponed);
        let scheduler = with_task(LAUNCHER);
        let change = sync(&scheduler, false, Some(Path::new(LAUNCHER)), false).unwrap();
        assert_eq!(change, AutostartChange::Unchanged);
        assert!(scheduler.calls.borrow().is_empty());
    }

    #[test]
    fn a_matching_task_is_left_alone_whatever_the_case() {
        let scheduler = with_task(&LAUNCHER.to_uppercase());
        let change = sync(&scheduler, true, Some(Path::new(LAUNCHER)), true).unwrap();
        assert_eq!(change, AutostartChange::Unchanged);
        assert!(scheduler.calls.borrow().is_empty());
    }

    #[test]
    fn a_task_for_another_program_is_replaced() {
        let scheduler = with_task(r"D:\Old\Rewind.exe");
        let change = sync(&scheduler, true, Some(Path::new(LAUNCHER)), true).unwrap();
        assert_eq!(change, AutostartChange::Registered);
        assert_eq!(
            scheduler.task.borrow().as_deref(),
            Some(Path::new(LAUNCHER))
        );
    }

    #[test]
    fn turning_it_off_removes_the_task() {
        let scheduler = with_task(LAUNCHER);
        let change = sync(&scheduler, false, Some(Path::new(LAUNCHER)), true).unwrap();
        assert_eq!(change, AutostartChange::Unregistered);
        assert!(scheduler.task.borrow().is_none());
        let change = sync(&scheduler, false, Some(Path::new(LAUNCHER)), true).unwrap();
        assert_eq!(change, AutostartChange::Unchanged);
    }

    #[test]
    fn a_build_that_is_not_installed_never_touches_the_task() {
        let scheduler = with_task(LAUNCHER);
        assert_eq!(
            sync(&scheduler, false, None, true).unwrap(),
            AutostartChange::Unchanged
        );
        assert!(scheduler.calls.borrow().is_empty());
    }

    #[test]
    fn a_declined_admin_prompt_is_an_error() {
        let scheduler = FakeScheduler {
            refuse: true,
            ..FakeScheduler::default()
        };
        assert!(sync(&scheduler, true, Some(Path::new(LAUNCHER)), true).is_err());
        assert!(scheduler.task.borrow().is_none());
    }
}
