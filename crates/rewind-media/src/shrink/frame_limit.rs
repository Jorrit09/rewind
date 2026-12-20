/// Drops frames so that at most `fps` frames a second are left, spread evenly.
pub(crate) struct FrameLimit {
    interval: f64,
    next: Option<f64>,
}

impl FrameLimit {
    /// `ticks_per_second` is the time base of the timestamps.
    pub fn new(fps: u32, ticks_per_second: f64) -> Self {
        Self {
            interval: ticks_per_second / f64::from(fps.max(1)),
            next: None,
        }
    }

    pub fn keep(&mut self, pts: i64) -> bool {
        let time = pts as f64;
        if self.next.is_some_and(|next| time < next) {
            return false;
        }
        let slot = match self.next {
            Some(next) if time - next < self.interval => next,
            _ => time,
        };
        self.next = Some(slot + self.interval);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKS: f64 = 90_000.0;

    fn kept(limit: &mut FrameLimit, source_fps: f64, seconds: f64) -> usize {
        let frames = (source_fps * seconds) as i64;
        (0..frames)
            .filter(|&i| limit.keep((i as f64 * TICKS / source_fps) as i64))
            .count()
    }

    #[test]
    fn a_fast_recording_keeps_the_limit() {
        let mut limit = FrameLimit::new(60, TICKS);
        let count = kept(&mut limit, 141.0, 10.0);
        assert!((598..=602).contains(&count), "{count}");
    }

    #[test]
    fn a_slow_recording_keeps_every_frame() {
        let mut limit = FrameLimit::new(60, TICKS);
        assert_eq!(kept(&mut limit, 30.0, 2.0), 60);
    }

    #[test]
    fn a_pause_does_not_bunch_up_frames_after_it() {
        let mut limit = FrameLimit::new(60, TICKS);
        assert!(limit.keep(0));
        assert!(limit.keep(5 * 90_000));
        assert!(!limit.keep(5 * 90_000 + 100));
        assert!(limit.keep(5 * 90_000 + 1500));
    }
}
