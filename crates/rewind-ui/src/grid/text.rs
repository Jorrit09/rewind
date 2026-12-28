use std::time::Duration;

use rewind_core::naming::LocalTime;

const SEPARATOR: &str = " · ";

pub fn duration_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn details_text(time: Option<LocalTime>, game: Option<&str>, size: Option<&str>) -> String {
    let time = time.map(|t| format!("{:02}:{:02}", t.hour, t.minute));
    [time.as_deref(), game, size]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: LocalTime = LocalTime {
        year: 2026,
        month: 12,
        day: 21,
        hour: 15,
        minute: 8,
        second: 3,
    };

    #[test]
    fn durations_read_like_a_player() {
        for (seconds, text) in [(0, "0:00"), (45, "0:45"), (605, "10:05"), (3723, "1:02:03")] {
            assert_eq!(duration_text(Duration::from_secs(seconds)), text);
        }
        assert_eq!(duration_text(Duration::from_millis(45_999)), "0:45");
    }

    #[test]
    fn details_skip_what_is_unknown() {
        assert_eq!(
            details_text(Some(DAY), Some("Rocket League"), Some("226 MB")),
            "15:08 · Rocket League · 226 MB"
        );
        assert_eq!(
            details_text(None, Some("Desktop"), Some("1.2 GB")),
            "Desktop · 1.2 GB"
        );
        assert_eq!(details_text(None, None, Some("5 MB")), "5 MB");
        assert_eq!(details_text(Some(DAY), None, None), "15:08");
    }
}
