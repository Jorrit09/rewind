#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalTime {
    /// Days since 1970-01-01, so two dates can be compared or subtracted.
    pub fn day_number(&self) -> i64 {
        let month = i64::from(self.month);
        let year = i64::from(self.year) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

pub const CLIP_EXTENSION: &str = "mp4";
const FALLBACK: &str = "Clip";
pub const NO_GAME_FOLDER: &str = "Desktop";
const MAX_PREFIX_CHARS: usize = 80;

/// How often a name that is taken gets another number.
pub const MAX_NAME_NUMBER: u32 = 999;

/// The name to try the `number`th time: the first is the name itself.
pub fn numbered(name: &str, number: u32) -> String {
    if number == 1 {
        name.to_owned()
    } else {
        format!("{name} ({number})")
    }
}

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

/// The order in which the user's region writes a date.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DateOrder {
    #[default]
    DayMonth,
    MonthDay,
    YearFirst,
}

impl DateOrder {
    /// Reads the order from a short date pattern such as `d-M-yyyy` or `M/d/yyyy`.
    pub fn from_pattern(pattern: &str) -> Self {
        let unquoted: String = pattern.split('\'').step_by(2).collect();
        let at = |part: char| unquoted.find(part).unwrap_or(usize::MAX);
        let (year, month, day) = (at('y'), at('M'), at('d'));
        if year < month && year < day {
            Self::YearFirst
        } else if month < day {
            Self::MonthDay
        } else {
            Self::DayMonth
        }
    }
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
    fn day_numbers_count_days_across_months_and_leap_years() {
        let day = |year, month, day| {
            LocalTime {
                year,
                month,
                day,
                ..TIME
            }
            .day_number()
        };
        assert_eq!(day(1970, 1, 1), 0);
        assert_eq!(day(2000, 3, 1) - day(2000, 2, 28), 2);
        assert_eq!(day(2100, 3, 1) - day(2100, 2, 28), 1);
        assert_eq!(day(2027, 1, 1) - day(2026, 12, 31), 1);
        assert_eq!(day(2026, 12, 21), 20_808);
    }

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

    #[test]
    fn date_order_follows_the_region_pattern() {
        for (pattern, order) in [
            ("d-M-yyyy", DateOrder::DayMonth),
            ("dd.MM.yyyy", DateOrder::DayMonth),
            ("M/d/yyyy", DateOrder::MonthDay),
            ("yyyy/MM/dd", DateOrder::YearFirst),
            ("yyyy-MM-dd", DateOrder::YearFirst),
            ("'day' M/d/yyyy", DateOrder::MonthDay),
            ("", DateOrder::DayMonth),
        ] {
            assert_eq!(DateOrder::from_pattern(pattern), order, "{pattern}");
        }
    }
}
