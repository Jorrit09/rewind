use rewind_core::naming::DateOrder;
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SSHORTDATE};
use windows::core::PCWSTR;

const PATTERN_LENGTH: usize = 80;

/// How the user's Windows region orders a date.
pub fn date_order() -> DateOrder {
    let mut pattern = [0u16; PATTERN_LENGTH];
    let written = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SSHORTDATE, Some(&mut pattern)) };
    let length = usize::try_from(written).unwrap_or(0).saturating_sub(1);
    DateOrder::from_pattern(&String::from_utf16_lossy(
        &pattern[..length.min(PATTERN_LENGTH)],
    ))
}
