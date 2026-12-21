#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

pub const CLIP_EXTENSION: &str = "mp4";
const FALLBACK: &str = "Clip";
pub const NO_GAME_FOLDER: &str = "Desktop";
const MAX_PREFIX_CHARS: usize = 80;

pub fn clip_stem(prefix: &str, time: LocalTime) -> String {
    stamped(&safe_name(prefix), time)
}

fn stamped(name: &str, time: LocalTime) -> String {
    let LocalTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = time;
    format!("{name} {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}")
}

pub fn clip_place(game: Option<&str>, time: LocalTime) -> (String, String) {
    let folder = safe_name(game.unwrap_or(NO_GAME_FOLDER));
    let stem = stamped(&folder, time);
    (folder, stem)
}

pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(MAX_PREFIX_CHARS)
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let joined = words.join(" ");
    let trimmed = joined.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || is_reserved(trimmed) {
        FALLBACK.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or_default();
    matches!(base, "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: LocalTime = LocalTime {
        year: 2026,
        month: 12,
        day: 1,
        hour: 9,
        minute: 4,
        second: 5,
    };

    #[test]
    fn stems_sort_by_time() {
        assert_eq!(clip_stem("Rewind", TIME), "Rewind 2026-12-01 09-04-05");
    }

    #[test]
    fn clips_go_to_a_folder_per_game() {
        assert_eq!(
            clip_place(Some("Half-Life: Alyx"), TIME),
            (
                "Half-Life Alyx".to_owned(),
                "Half-Life Alyx 2026-12-01 09-04-05".to_owned()
            )
        );
        assert_eq!(
            clip_place(None, TIME),
            (
                "Desktop".to_owned(),
                "Desktop 2026-12-01 09-04-05".to_owned()
            )
        );
        assert_eq!(clip_place(Some("..."), TIME).0, "Clip");
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("Half-Life: Alyx"), "Half-Life Alyx");
        assert_eq!(safe_name("  a/b\\c*?  "), "a b c");
        assert_eq!(safe_name("dots..."), "dots");
        assert_eq!(safe_name("tab\there"), "tab here");
        assert_eq!(safe_name(""), "Clip");
        assert_eq!(safe_name("???"), "Clip");
        assert_eq!(safe_name("con"), "Clip");
        assert_eq!(safe_name("COM1"), "Clip");
        assert_eq!(safe_name("Command"), "Command");
        assert_eq!(safe_name("Ünïcødé 游戏"), "Ünïcødé 游戏");
        assert_eq!(safe_name(&"x".repeat(200)).chars().count(), 80);
    }
}
