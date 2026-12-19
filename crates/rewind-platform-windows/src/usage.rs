use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessUsage {
    pub cpu_time: Duration,
    pub private_bytes: u64,
}

pub fn process_usage() -> ProcessUsage {
    let process = unsafe { GetCurrentProcess() };
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let cpu_time = match unsafe { GetProcessTimes(process, created, exited, kernel, user) } {
        Ok(()) => ticks(*kernel) + ticks(*user),
        Err(_) => Duration::ZERO,
    };
    let mut memory = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(0),
        ..Default::default()
    };
    let private_bytes =
        match unsafe { GetProcessMemoryInfo(process, (&raw mut memory).cast(), memory.cb) } {
            Ok(()) => memory.PrivateUsage as u64,
            Err(_) => 0,
        };
    ProcessUsage {
        cpu_time,
        private_bytes,
    }
}

pub(crate) fn ticks(time: FILETIME) -> Duration {
    let hundreds = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Duration::from_nanos(hundreds.saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_grows_with_work() {
        let before = process_usage();
        let mut x = 0u64;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(200) {
            x = std::hint::black_box(x.wrapping_add(1));
        }
        let after = process_usage();
        assert!(after.cpu_time > before.cpu_time);
        assert!(after.private_bytes > 0);
    }
}
