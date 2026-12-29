/// Leaves at most `fps` frames a second: of the frames that come in, the ones closest to an even beat.
pub struct FrameLimit {
    interval: f64,
    /// When the next frame is due.
    due: Option<f64>,
    last: Option<f64>,
}

impl FrameLimit {
    /// `ticks_per_second` is the clock of the times given to [`Self::keep`].
    pub fn new(fps: u32, ticks_per_second: f64) -> Self {
        Self {
            interval: ticks_per_second / f64::from(fps.max(1)),
            due: None,
            last: None,
        }
    }

    pub fn keep(&mut self, time: f64) -> bool {
        let gap = self
            .last
            .map_or(0.0, |last| (time - last).clamp(0.0, self.interval));
        self.last = Some(time);
        let slot = match self.due {
            // The frame after this one will be closer.
            Some(due) if time < due - gap / 2.0 => return false,
            Some(due) if time - due < self.interval => due,
            _ => time,
        };
        self.due = Some(slot + self.interval);
        true
    }

    /// Uses the next beat for a frame that was not kept, and returns its time.
    pub fn fill(&mut self) -> Option<f64> {
        let due = self.due?;
        self.due = Some(due + self.interval);
        Some(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKS: f64 = 90_000.0;

    /// Frames of a game at `fps` on a screen with `refresh_rate`: each shows at the next refresh.
    fn on_screen(fps: f64, refresh_rate: f64, seconds: f64) -> Vec<f64> {
        let mut refreshes: Vec<i64> = (0..(fps * seconds) as i64)
            .map(|i| (i as f64 * refresh_rate / fps - 1e-6).ceil() as i64)
            .collect();
        refreshes.dedup();
        refreshes
            .iter()
            .map(|&n| n as f64 * TICKS / refresh_rate)
            .collect()
    }

    fn kept(limit: u32, times: &[f64]) -> Vec<f64> {
        let mut limit = FrameLimit::new(limit, TICKS);
        times.iter().copied().filter(|&t| limit.keep(t)).collect()
    }

    #[test]
    fn a_fast_screen_gives_exactly_the_limit() {
        for refresh_rate in [120.0, 144.0, 165.0, 174.0, 240.0, 360.0] {
            for limit in [30, 60, 90, 120] {
                let times = on_screen(refresh_rate, refresh_rate, 10.0);
                let count = kept(limit, &times).len();
                let expected = limit as usize * 10;
                assert!(
                    count.abs_diff(expected) <= 1,
                    "{limit} of {refresh_rate}: {count}"
                );
            }
        }
    }

    #[test]
    fn frames_stay_close_to_an_even_beat() {
        let refresh = TICKS / 174.0;
        let kept = kept(60, &on_screen(174.0, 174.0, 10.0));
        for (i, time) in kept.iter().enumerate() {
            let off = (time - i as f64 * TICKS / 60.0).abs();
            assert!(off <= refresh / 2.0 + 1.0, "frame {i} is {off} off");
        }
    }

    #[test]
    fn a_game_at_the_limit_keeps_every_frame() {
        let times = on_screen(60.0, 174.0, 10.0);
        assert_eq!(kept(60, &times).len(), times.len());
    }

    #[test]
    fn a_slow_recording_keeps_every_frame() {
        let times = on_screen(30.0, 174.0, 10.0);
        assert_eq!(kept(60, &times).len(), times.len());
    }

    #[test]
    fn a_pause_does_not_bunch_up_frames_after_it() {
        let mut limit = FrameLimit::new(60, TICKS);
        assert!(limit.keep(0.0));
        assert!(limit.keep(5.0 * TICKS));
        assert!(!limit.keep(5.0 * TICKS + 100.0));
        assert!(limit.keep(5.0 * TICKS + 1500.0));
    }

    #[test]
    fn a_filled_beat_is_not_used_again() {
        let mut limit = FrameLimit::new(60, TICKS);
        assert_eq!(limit.fill(), None);
        assert!(limit.keep(0.0));
        assert!(!limit.keep(400.0));
        assert_eq!(limit.fill(), Some(1500.0));
        assert!(!limit.keep(1900.0));
        assert!(limit.keep(3000.0));
    }
}
