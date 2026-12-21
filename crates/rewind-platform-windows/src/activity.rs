use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetSystemTimes};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};

use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::usage::ticks;

const AC_OFFLINE: u8 = 0;

/// Whether a fullscreen app, game, video or presentation fills the screen.
pub fn fullscreen_app() -> bool {
    matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
    )
}

/// Whether the window in front belongs to this process.
pub fn own_window_in_front() -> bool {
    let mut process = 0;
    let window = unsafe { GetForegroundWindow() };
    !window.is_invalid()
        && unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) } != 0
        && process == unsafe { GetCurrentProcessId() }
}

/// Whether the pc runs on its battery; a desktop or an unknown state counts as plugged in.
pub fn on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == AC_OFFLINE
}

/// Measures how busy all processors are between two samples, leaving out given CPU time.
#[derive(Debug, Default)]
pub struct CpuMeter {
    last: Option<(Duration, Duration)>,
}

impl CpuMeter {
    /// The share of processor time in use since the last sample, from 0 to 1, minus
    /// `excluded`: CPU time spent in that period by processes that should not count.
    /// The first sample, or one that cannot be read, returns NaN.
    pub fn sample(&mut self, excluded: Duration) -> f32 {
        let Some(now) = system_times() else {
            self.last = None;
            return f32::NAN;
        };
        let Some((busy_before, total_before)) = self.last.replace(now) else {
            return f32::NAN;
        };
        let (busy, total) = now;
        let total = total.saturating_sub(total_before);
        if total.is_zero() {
            return f32::NAN;
        }
        let busy = busy.saturating_sub(busy_before).saturating_sub(excluded);
        (busy.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0) as f32
    }
}

fn system_times() -> Option<(Duration, Duration)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let total = ticks(kernel) + ticks(user);
    Some((total.saturating_sub(ticks(idle)), total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sample_is_unknown_and_later_ones_are_a_share() {
        let mut meter = CpuMeter::default();
        assert!(meter.sample(Duration::ZERO).is_nan());
        std::thread::sleep(Duration::from_millis(50));
        let share = meter.sample(Duration::ZERO);
        assert!((0.0..=1.0).contains(&share), "{share}");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(meter.sample(Duration::from_secs(3600)), 0.0);
    }

    #[test]
    fn power_and_fullscreen_can_be_read() {
        let _ = on_battery();
        let _ = fullscreen_app();
        assert!(!own_window_in_front(), "a test process has no window");
    }
}
