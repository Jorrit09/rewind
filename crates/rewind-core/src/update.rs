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

#[cfg(test)]
mod tests {
    use super::*;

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
