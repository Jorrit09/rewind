use std::time::{Duration, Instant};

pub const IDLE_FOR: Duration = Duration::from_secs(60);
pub const MAX_OTHER_CPU: f32 = 0.5;

/// What the pc is doing right now, apart from shrinking itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Activity {
    pub game: bool,
    pub fullscreen: bool,
    pub on_battery: bool,
    /// Share of all processors in use by other programs, from 0 to 1.
    pub other_cpu: f32,
}

impl Activity {
    fn blocks(&self) -> bool {
        self.game || self.fullscreen || self.on_battery
    }
}

/// Decides when shrinking may run: only after the pc has been quiet for [`IDLE_FOR`],
/// and never while a game or fullscreen app runs or the laptop is on battery.
#[derive(Debug, Default)]
pub struct IdleRules {
    quiet_since: Option<Instant>,
}

impl IdleRules {
    pub fn may_shrink(&mut self, activity: &Activity, now: Instant, shrinking: bool) -> bool {
        let quiet_cpu = activity.other_cpu < MAX_OTHER_CPU;
        let busy = !shrinking && !quiet_cpu;
        if activity.blocks() || busy {
            self.quiet_since = None;
            return false;
        }
        let since = *self.quiet_since.get_or_insert(now);
        shrinking || now.saturating_duration_since(since) >= IDLE_FOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Activity = Activity {
        game: false,
        fullscreen: false,
        on_battery: false,
        other_cpu: 0.1,
    };

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn starts_after_a_quiet_minute() {
        let start = Instant::now();
        let mut rules = IdleRules::default();
        assert!(!rules.may_shrink(&QUIET, start, false));
        assert!(!rules.may_shrink(&QUIET, after(start, 59), false));
        assert!(rules.may_shrink(&QUIET, after(start, 60), false));
    }

    #[test]
    fn a_busy_moment_restarts_the_minute() {
        let start = Instant::now();
        let mut rules = IdleRules::default();
        rules.may_shrink(&QUIET, start, false);
        let busy = Activity {
            other_cpu: 0.8,
            ..QUIET
        };
        assert!(!rules.may_shrink(&busy, after(start, 50), false));
        assert!(!rules.may_shrink(&QUIET, after(start, 70), false));
        assert!(rules.may_shrink(&QUIET, after(start, 130), false));
    }

    #[test]
    fn games_fullscreen_and_battery_stop_shrinking_at_once() {
        let start = Instant::now();
        for activity in [
            Activity {
                game: true,
                ..QUIET
            },
            Activity {
                fullscreen: true,
                ..QUIET
            },
            Activity {
                on_battery: true,
                ..QUIET
            },
        ] {
            let mut rules = IdleRules::default();
            rules.may_shrink(&QUIET, start, false);
            assert!(rules.may_shrink(&QUIET, after(start, 60), false));
            assert!(!rules.may_shrink(&activity, after(start, 61), true));
            assert!(!rules.may_shrink(&QUIET, after(start, 62), false));
        }
    }

    #[test]
    fn an_unknown_cpu_load_counts_as_busy() {
        let start = Instant::now();
        let mut rules = IdleRules::default();
        let unknown = Activity {
            other_cpu: f32::NAN,
            ..QUIET
        };
        assert!(!rules.may_shrink(&unknown, start, false));
        assert!(!rules.may_shrink(&unknown, after(start, 120), false));
    }

    #[test]
    fn other_programs_using_cpu_do_not_stop_a_running_shrink() {
        let start = Instant::now();
        let mut rules = IdleRules::default();
        rules.may_shrink(&QUIET, start, false);
        let busy = Activity {
            other_cpu: 0.9,
            ..QUIET
        };
        assert!(rules.may_shrink(&busy, after(start, 90), true));
    }

    #[test]
    fn a_clock_that_goes_backwards_does_not_start_shrinking() {
        let start = Instant::now() + Duration::from_secs(600);
        let mut rules = IdleRules::default();
        rules.may_shrink(&QUIET, start, false);
        assert!(!rules.may_shrink(&QUIET, start - Duration::from_secs(5), false));
    }
}
