use rewind_core::naming::LocalTime;
use rewind_core::time::Timestamp;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetLocalTime;

const TICKS_PER_SECOND: u128 = 10_000_000;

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
    let now = unsafe { GetLocalTime() };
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
