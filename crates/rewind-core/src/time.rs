use std::time::Duration;

const TICKS_PER_SECOND: u64 = 10_000_000;

/// 100 ns ticks on the system's QPC clock, the clock that both WGC frames and WASAPI packets use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(u64);

impl Timestamp {
    pub const fn from_ticks(ticks: u64) -> Self {
        Self(ticks)
    }

    pub const fn ticks(self) -> u64 {
        self.0
    }

    pub fn duration_since(self, earlier: Timestamp) -> Duration {
        let ticks = self.0.saturating_sub(earlier.0);
        Duration::new(
            ticks / TICKS_PER_SECOND,
            (ticks % TICKS_PER_SECOND * 100) as u32,
        )
    }

    pub fn saturating_add(self, duration: Duration) -> Self {
        let ticks = duration.as_nanos() / 100;
        Self(
            self.0
                .saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_between_timestamps() {
        let a = Timestamp::from_ticks(10_000_000);
        let b = Timestamp::from_ticks(25_000_001);
        assert_eq!(b.duration_since(a), Duration::new(1, 500_000_100));
        assert_eq!(a.duration_since(b), Duration::ZERO);
    }

    #[test]
    fn adding_durations() {
        let t = Timestamp::from_ticks(5);
        assert_eq!(t.saturating_add(Duration::from_millis(1)).ticks(), 10_005);
        assert_eq!(t.saturating_add(Duration::from_nanos(99)).ticks(), 5);
        assert_eq!(t.saturating_add(Duration::MAX).ticks(), u64::MAX);
    }
}
