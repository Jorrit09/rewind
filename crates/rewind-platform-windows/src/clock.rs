use rewind_core::naming::LocalTime;
use rewind_core::time::Timestamp;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

const TICKS_PER_SECOND: u128 = 10_000_000;
const FILETIME_TICKS_PER_MILLI: i64 = 10_000;
/// 1970-01-01 in FILETIME ticks, which count from 1601.
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

pub fn now() -> Timestamp {
    let (mut counter, mut frequency) = (0i64, 0i64);
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    let (Ok(counter), Ok(frequency)) = (u128::try_from(counter), u128::try_from(frequency)) else {
        return Timestamp::default();
    };
    let ticks = counter * TICKS_PER_SECOND / frequency.max(1);
    Timestamp::from_ticks(u64::try_from(ticks).unwrap_or(u64::MAX))
}

pub fn local_time() -> LocalTime {
    from_system_time(unsafe { GetLocalTime() })
}

/// The local wall-clock time of a moment given in milliseconds since the Unix epoch.
pub fn local_time_at(unix_ms: i64) -> Option<LocalTime> {
    let ticks = unix_ms
        .checked_mul(FILETIME_TICKS_PER_MILLI)?
        .checked_add(UNIX_EPOCH_TICKS)?;
    let ticks = u64::try_from(ticks).ok()?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&raw const file_time, &raw mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local).ok()?;
    }
    Some(from_system_time(local))
}

fn from_system_time(now: SYSTEMTIME) -> LocalTime {
    LocalTime {
        year: now.wYear,
        month: u8::try_from(now.wMonth).unwrap_or(1),
        day: u8::try_from(now.wDay).unwrap_or(1),
        hour: u8::try_from(now.wHour).unwrap_or(0),
        minute: u8::try_from(now.wMinute).unwrap_or(0),
        second: u8::try_from(now.wSecond).unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_turns_into_local_time() {
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let at = local_time_at(i64::try_from(unix_ms).unwrap()).unwrap();
        let now = local_time();
        assert_eq!(
            (at.year, at.month, at.day, at.hour),
            (now.year, now.month, now.day, now.hour)
        );
        assert!(local_time_at(i64::MAX).is_none());
        assert!(local_time_at(-UNIX_EPOCH_TICKS).is_none());
    }

    #[test]
    fn now_moves_forward() {
        let first = now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let elapsed = now().duration_since(first);
        assert!(
            elapsed >= std::time::Duration::from_millis(15),
            "{elapsed:?}"
        );
        assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
    }

    #[test]
    fn local_time_is_plausible() {
        let now = local_time();
        assert!(now.year >= 2024);
        assert!((1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 61);
    }
}
