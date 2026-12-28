use std::time::{Duration, Instant};

/// Sound this far from the clock is out of step; closer, the clock slowly gives way to it.
pub(super) const TOLERANCE: f64 = 0.04;
const GIVE_WAY: f64 = 0.02;

/// Where a clip is, in seconds. It runs on its own and sound corrects it a little, so pictures
/// follow it evenly.
#[derive(Debug, Clone, Copy)]
pub(super) struct Clock {
    at: f64,
    since: Option<Instant>,
    speed: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            at: 0.0,
            since: None,
            speed: 1.0,
        }
    }
}

impl Clock {
    pub fn at(&self, now: Instant) -> f64 {
        match self.since {
            Some(since) => {
                self.at + now.saturating_duration_since(since).as_secs_f64() * self.speed
            }
            None => self.at,
        }
    }

    pub fn after(&self, now: Instant, wait: Duration) -> f64 {
        self.at(now) + wait.as_secs_f64() * self.speed
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn run(&mut self, now: Instant) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }

    pub fn stop(&mut self, now: Instant) {
        self.at = self.at(now);
        self.since = None;
    }

    pub fn set(&mut self, at: f64, now: Instant) {
        self.at = at;
        self.since = self.since.map(|_| now);
    }

    pub fn set_speed(&mut self, speed: f64, now: Instant) {
        self.set(self.at(now), now);
        self.speed = speed;
    }

    /// Moves a bit towards the sound, which is `ahead` seconds further.
    pub fn give_way(&mut self, ahead: f64) {
        self.at += ahead.clamp(-TOLERANCE, TOLERANCE) * GIVE_WAY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn runs_at_its_speed_and_stands_still_when_stopped() {
        let start = Instant::now();
        let mut clock = Clock::default();
        assert_eq!(clock.at(start + SECOND), 0.0);
        clock.run(start);
        assert_eq!(clock.at(start + SECOND), 1.0);
        clock.set_speed(0.5, start + SECOND);
        assert_eq!(clock.at(start + 3 * SECOND), 2.0);
        assert_eq!(clock.after(start + 3 * SECOND, SECOND), 2.5);
        clock.stop(start + 3 * SECOND);
        assert_eq!(clock.at(start + 9 * SECOND), 2.0);
        clock.set(7.0, start + 9 * SECOND);
        assert!(!clock.running());
        assert_eq!(clock.at(start + 10 * SECOND), 7.0);
    }

    #[test]
    fn starting_twice_does_not_jump() {
        let start = Instant::now();
        let mut clock = Clock::default();
        clock.run(start);
        clock.run(start + SECOND);
        assert_eq!(clock.at(start + 2 * SECOND), 2.0);
    }

    #[test]
    fn sound_moves_it_only_a_little() {
        let now = Instant::now();
        let mut clock = Clock::default();
        clock.give_way(5.0);
        assert!(clock.at(now) > 0.0 && clock.at(now) < 0.001);
    }
}
