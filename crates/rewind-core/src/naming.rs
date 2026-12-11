#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

const FALLBACK: &str = "Clip";
const MAX_PREFIX_CHARS: usize = 80;

pub fn clip_stem(prefix: &str, time: LocalTime) -> String {
    let LocalTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = time;
    format!(
        "{} {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}",
        safe_name(prefix)
    )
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
