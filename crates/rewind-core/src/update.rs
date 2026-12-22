use std::time::Duration;

const FIRST_CHECK_AFTER: Duration = Duration::from_secs(2 * 60);
const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
const SPREAD: f64 = 0.25;

/// How long to wait before the next update check. `spread` in `0.0..=1.0` moves the
/// moment a little, so not every install asks GitHub at the same time.
pub fn next_check(first: bool, spread: f64) -> Duration {
    let base = if first {
        FIRST_CHECK_AFTER
    } else {
        CHECK_EVERY
    };
    let spread = if spread.is_nan() {
        0.0
    } else {
        spread.clamp(0.0, 1.0)
    };
    let factor = 1.0 - SPREAD + 2.0 * SPREAD * spread;
    base.mul_f64(factor)
}

/// A release version as one number, to pass between processes; 0 never stands for a release.
pub fn version_code(version: &str) -> Option<u64> {
    let mut parts = version.split('.').map(str::parse::<u16>);
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let code = u64::from(major) << 32 | u64::from(minor) << 16 | u64::from(patch);
    (code != 0).then_some(code)
}

pub fn version_from_code(code: u64) -> Option<String> {
    let part = |shift: u32| (code >> shift) & 0xFFFF;
    (code != 0 && code >> 48 == 0).then(|| format!("{}.{}.{}", part(32), part(16), part(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_survives_the_trip_between_processes() {
        for version in ["0.0.1", "0.5.1", "1.0.0", "12.34.65535"] {
            let code = version_code(version).unwrap();
            assert_eq!(version_from_code(code).as_deref(), Some(version));
        }
        for version in ["", "0.5", "0.5.1.2", "0.5.1-beta", "0.5.65536", "0.0.0"] {
            assert_eq!(version_code(version), None);
        }
        assert_eq!(version_from_code(0), None);
        assert_eq!(version_from_code(1 << 48), None);
    }

    #[test]
    fn checks_soon_after_start_then_every_few_hours() {
        assert_eq!(next_check(true, 0.5), FIRST_CHECK_AFTER);
        assert_eq!(next_check(false, 0.5), CHECK_EVERY);
    }

    #[test]
    fn the_spread_stays_within_a_quarter() {
        assert_eq!(next_check(false, 0.0), CHECK_EVERY.mul_f64(0.75));
        assert_eq!(next_check(false, 1.0), CHECK_EVERY.mul_f64(1.25));
        assert_eq!(next_check(false, -3.0), CHECK_EVERY.mul_f64(0.75));
        assert_eq!(next_check(false, f64::NAN), CHECK_EVERY.mul_f64(0.75));
    }
}
