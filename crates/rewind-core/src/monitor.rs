use serde::{Deserialize, Serialize};

use crate::platform::{MonitorId, MonitorInfo};

const AUTOMATIC: &str = "automatic";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum MonitorChoice {
    #[default]
    Automatic,
    Fixed(String),
}

impl MonitorChoice {
    pub fn is_fixed_to(&self, monitor: &MonitorInfo) -> bool {
        match self {
            Self::Fixed(wanted) => {
                monitor.id.0 == *wanted || monitor.name.eq_ignore_ascii_case(wanted)
            }
            Self::Automatic => false,
        }
    }
}

impl From<String> for MonitorChoice {
    fn from(text: String) -> Self {
        let text = text.trim();
        if text.eq_ignore_ascii_case(AUTOMATIC) {
            Self::Automatic
        } else {
            Self::Fixed(text.to_owned())
        }
    }
}

impl From<MonitorChoice> for String {
    fn from(choice: MonitorChoice) -> Self {
        match choice {
            MonitorChoice::Automatic => AUTOMATIC.to_owned(),
            MonitorChoice::Fixed(name) => name,
        }
    }
}

pub fn choose_monitor<'a>(
    choice: &MonitorChoice,
    monitors: &'a [MonitorInfo],
    game: Option<&MonitorId>,
    current: Option<&MonitorId>,
) -> Option<&'a MonitorInfo> {
    let by_id = |id: Option<&MonitorId>| monitors.iter().find(|m| Some(&m.id) == id);
    monitors
        .iter()
        .find(|m| choice.is_fixed_to(m))
        .or_else(|| by_id(game))
        .or_else(|| by_id(current))
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: &str, name: &str, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: MonitorId(id.to_owned()),
            name: name.to_owned(),
            width: 2560,
            height: 1440,
            refresh_rate: 144,
            primary,
        }
    }

    fn monitors() -> Vec<MonitorInfo> {
        vec![
            monitor("left", "DELL S2721DGF", false),
            monitor("main", "LG ULTRAGEAR", true),
        ]
    }

    fn id(text: &str) -> MonitorId {
        MonitorId(text.to_owned())
    }

    fn chosen(
        choice: &MonitorChoice,
        monitors: &[MonitorInfo],
        game: Option<&str>,
        current: Option<&str>,
    ) -> Option<String> {
        let game = game.map(id);
        let current = current.map(id);
        choose_monitor(choice, monitors, game.as_ref(), current.as_ref()).map(|m| m.id.0.clone())
    }

    #[test]
    fn automatic_follows_the_game() {
        let auto = MonitorChoice::Automatic;
        let monitors = monitors();
        assert_eq!(
            chosen(&auto, &monitors, None, None).as_deref(),
            Some("main")
        );
        assert_eq!(
            chosen(&auto, &monitors, Some("left"), Some("main")).as_deref(),
            Some("left")
        );
        assert_eq!(
            chosen(&auto, &monitors, None, Some("left")).as_deref(),
            Some("left")
        );
        assert_eq!(
            chosen(&auto, &monitors, Some("gone"), Some("gone")).as_deref(),
            Some("main")
        );
    }

    #[test]
    fn a_fixed_monitor_wins_while_connected() {
        let monitors = monitors();
        for wanted in ["left", "dell s2721dgf"] {
            let fixed = MonitorChoice::Fixed(wanted.to_owned());
            assert_eq!(
                chosen(&fixed, &monitors, Some("main"), None).as_deref(),
                Some("left")
            );
        }
        let unplugged = MonitorChoice::Fixed("TV".to_owned());
        assert_eq!(
            chosen(&unplugged, &monitors, None, None).as_deref(),
            Some("main")
        );
    }

    #[test]
    fn without_a_primary_the_first_monitor_is_used() {
        let monitors = vec![monitor("only", "Only", false)];
        let auto = MonitorChoice::Automatic;
        assert_eq!(
            chosen(&auto, &monitors, None, None).as_deref(),
            Some("only")
        );
        assert_eq!(chosen(&auto, &[], None, None), None);
    }

    #[test]
    fn choices_read_from_text() {
        assert_eq!(
            MonitorChoice::from(" Automatic ".to_owned()),
            MonitorChoice::Automatic
        );
        assert_eq!(
            MonitorChoice::from("DELL S2721DGF".to_owned()),
            MonitorChoice::Fixed("DELL S2721DGF".to_owned())
        );
        assert_eq!(String::from(MonitorChoice::Automatic), "automatic");
    }
}
