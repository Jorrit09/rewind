use std::time::{Duration, Instant};

const GIVE_UP_AFTER: Duration = Duration::from_secs(3 * 60);

#[derive(Clone, PartialEq, Debug)]
pub struct Update {
    pub version: String,
    pub installing: bool,
}

/// Follows an update from the moment it is ready until the new recorder answers.
#[derive(Default)]
pub struct UpdateProgress(Option<Install>);

struct Install {
    version: String,
    since: Instant,
    recorder_gone: bool,
}

impl UpdateProgress {
    pub fn installing(&self) -> bool {
        self.0.is_some()
    }

    pub fn begin(&mut self, version: String, now: Instant) {
        self.0 = Some(Install {
            version,
            since: now,
            recorder_gone: false,
        });
    }

    /// What to show, from whether the recorder answers and the version it can install.
    pub fn follow(&mut self, answers: bool, ready: Option<String>, now: Instant) -> Option<Update> {
        if let Some(install) = &mut self.0 {
            install.recorder_gone |= !answers;
            let back = answers && (install.recorder_gone || ready.is_none());
            if back || now.duration_since(install.since) > GIVE_UP_AFTER {
                self.0 = None;
            }
        }
        match &self.0 {
            Some(install) => Some(Update {
                version: install.version.clone(),
                installing: true,
            }),
            None => ready.map(|version| Update {
                version,
                installing: false,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(installing: bool) -> Option<Update> {
        Some(Update {
            version: "0.5.1".to_owned(),
            installing,
        })
    }

    fn ready() -> Option<String> {
        Some("0.5.1".to_owned())
    }

    #[test]
    fn shows_an_update_only_when_one_is_ready() {
        let mut progress = UpdateProgress::default();
        let now = Instant::now();
        assert_eq!(progress.follow(true, None, now), None);
        assert_eq!(progress.follow(true, ready(), now), update(false));
        assert_eq!(progress.follow(false, None, now), None);
    }

    #[test]
    fn keeps_installing_until_the_new_recorder_answers() {
        let mut progress = UpdateProgress::default();
        let now = Instant::now();
        progress.begin("0.5.1".to_owned(), now);
        assert_eq!(progress.follow(true, ready(), now), update(true));
        assert_eq!(progress.follow(false, None, now), update(true));
        assert_eq!(progress.follow(true, None, now), None);
        assert!(!progress.installing());
    }

    #[test]
    fn notices_the_new_recorder_when_the_restart_went_unseen() {
        let mut progress = UpdateProgress::default();
        let now = Instant::now();
        progress.begin("0.5.1".to_owned(), now);
        assert_eq!(progress.follow(true, None, now), None);
        assert!(!progress.installing());
    }

    #[test]
    fn offers_the_update_again_when_it_was_not_installed() {
        let mut progress = UpdateProgress::default();
        let now = Instant::now();
        progress.begin("0.5.1".to_owned(), now);
        progress.follow(false, None, now);
        assert_eq!(progress.follow(true, ready(), now), update(false));

        progress.begin("0.5.1".to_owned(), now);
        let later = now + GIVE_UP_AFTER + Duration::from_secs(1);
        assert_eq!(progress.follow(true, ready(), later), update(false));
    }
}
