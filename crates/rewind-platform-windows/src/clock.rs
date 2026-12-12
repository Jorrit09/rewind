use rewind_core::naming::LocalTime;
use windows::Win32::System::SystemInformation::GetLocalTime;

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
    fn local_time_is_plausible() {
        let now = local_time();
        assert!(now.year >= 2024);
        assert!((1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 61);
    }
}
