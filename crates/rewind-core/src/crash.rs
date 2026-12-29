use std::time::Duration;

use crate::naming::{LocalTime, clip_stem};

const MAX_QUICK_RESTARTS: u32 = 3;
const QUICK: Duration = Duration::from_secs(5 * 60);
pub const RESTARTS_ARG: &str = "--restarts";

pub fn restarts_from_args(args: impl IntoIterator<Item = String>) -> u32 {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == RESTARTS_ARG {
            return args.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
    }
    0
}

pub fn next_restart(restarts: u32, uptime: Duration) -> Option<u32> {
    let next = if uptime < QUICK { restarts + 1 } else { 1 };
    (next <= MAX_QUICK_RESTARTS).then_some(next)
}

pub fn report_name(time: LocalTime) -> String {
    format!("{}.txt", clip_stem("crash", time))
}

/// `calls` are places in the programs, which the debug files of that version turn into lines of code.
pub fn report(program: &str, version: &str, uptime: Duration, what: &str, calls: &str) -> String {
    format!(
        "{program} {version} crashed after {} s\n\n{what}\n\n{calls}\n",
        uptime.as_secs()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn restarts_are_read_from_the_arguments() {
        assert_eq!(restarts_from_args(args("rewind.exe")), 0);
        assert_eq!(restarts_from_args(args("rewind.exe --restarts 2")), 2);
        assert_eq!(restarts_from_args(args("rewind.exe --restarts")), 0);
        assert_eq!(restarts_from_args(args("rewind.exe --restarts x")), 0);
    }

    #[test]
    fn quick_crashes_stop_restarting() {
        let soon = Duration::from_secs(10);
        assert_eq!(next_restart(0, soon), Some(1));
        assert_eq!(next_restart(2, soon), Some(3));
        assert_eq!(next_restart(3, soon), None);
        assert_eq!(next_restart(3, Duration::from_secs(600)), Some(1));
    }

    #[test]
    fn reports_name_the_crash() {
        let time = LocalTime {
            year: 2026,
            month: 12,
            day: 12,
            hour: 11,
            minute: 40,
            second: 5,
        };
        assert_eq!(report_name(time), "crash 2026-12-12 11-40-05.txt");
        let text = report(
            "Rewind",
            "0.2.0",
            Duration::from_secs(61),
            "panicked at x",
            "trace",
        );
        assert!(text.starts_with("Rewind 0.2.0 crashed after 61 s"));
        assert!(text.contains("panicked at x") && text.contains("trace"));
    }
}
