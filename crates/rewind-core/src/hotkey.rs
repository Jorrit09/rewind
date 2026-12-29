use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Modifiers {
    pub fn is_empty(self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.win)
    }
}

const SYMBOLS: &str = "`-=[]\\;',./";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Letter(char),
    Digit(u8),
    Numpad(u8),
    Function(u8),
    Symbol(char),
    Space,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    PrintScreen,
    Pause,
}

const NAMED: &[(&str, Key)] = &[
    ("Space", Key::Space),
    ("Tab", Key::Tab),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Insert", Key::Insert),
    ("Ins", Key::Insert),
    ("Delete", Key::Delete),
    ("Del", Key::Delete),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PgUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("PgDn", Key::PageDown),
    ("PrintScreen", Key::PrintScreen),
    ("PrtSc", Key::PrintScreen),
    ("Pause", Key::Pause),
];

impl Key {
    pub fn all() -> impl Iterator<Item = Key> {
        let named = NAMED.iter().map(|&(_, key)| key);
        named
            .chain(('A'..='Z').map(Key::Letter))
            .chain((0..=9).map(Key::Digit))
            .chain((0..=9).map(Key::Numpad))
            .chain((1..=24).map(Key::Function))
            .chain(SYMBOLS.chars().map(Key::Symbol))
    }

    pub(crate) fn usable_alone(self) -> bool {
        matches!(
            self,
            Key::Function(_)
                | Key::Insert
                | Key::Delete
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::PrintScreen
                | Key::Pause
        )
    }

    pub(crate) fn is_valid(self) -> bool {
        match self {
            Key::Letter(c) => c.is_ascii_uppercase(),
            Key::Digit(d) | Key::Numpad(d) => d <= 9,
            Key::Function(n) => (1..=24).contains(&n),
            Key::Symbol(c) => SYMBOLS.contains(c),
            _ => true,
        }
    }

    fn parse(token: &str) -> Option<Self> {
        if let Some(&(_, key)) = NAMED
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(token))
        {
            return Some(key);
        }

        let upper = token.to_ascii_uppercase();
        let number = |s: &str| {
            s.parse::<u8>()
                .ok()
                .filter(|_| !s.starts_with('0') || s == "0")
        };
        let key = if let Some(rest) = upper.strip_prefix("NUM").filter(|r| !r.is_empty()) {
            Key::Numpad(number(rest)?)
        } else if let Some(rest) = upper.strip_prefix('F').filter(|r| !r.is_empty()) {
            Key::Function(number(rest)?)
        } else {
            let mut chars = upper.chars();
            match (chars.next()?, chars.next()) {
                (c @ 'A'..='Z', None) => Key::Letter(c),
                (c @ '0'..='9', None) => Key::Digit(c as u8 - b'0'),
                (c, None) => Key::Symbol(c),
                _ => return None,
            }
        };
        key.is_valid().then_some(key)
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Letter(c) | Key::Symbol(c) => write!(f, "{c}"),
            Key::Digit(d) => write!(f, "{d}"),
            Key::Numpad(d) => write!(f, "Num{d}"),
            Key::Function(n) => write!(f, "F{n}"),
            named => {
                let name = NAMED
                    .iter()
                    .find(|(_, k)| k == named)
                    .map_or("?", |(n, _)| n);
                f.write_str(name)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hotkey {
    modifiers: Modifiers,
    key: Key,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
    #[error("hotkey is empty")]
    Empty,
    #[error("hotkey has an empty part, check the `+` signs")]
    EmptyPart,
    #[error("unknown key `{0}`")]
    UnknownKey(String),
    #[error("hotkey has more than one key")]
    MultipleKeys,
    #[error("hotkey has no key, only modifiers")]
    NoKey,
    #[error("modifier `{0}` is used twice")]
    DuplicateModifier(String),
    #[error(
        "`{0}` needs at least one modifier; only F1-F24, Insert, Delete, Home, End, PageUp, PageDown, PrintScreen and Pause can be used alone"
    )]
    NeedsModifier(String),
}

impl Hotkey {
    pub fn new(modifiers: Modifiers, key: Key) -> Result<Self, HotkeyError> {
        if !key.is_valid() {
            return Err(HotkeyError::UnknownKey(format!("{key:?}")));
        }
        if modifiers.is_empty() && !key.usable_alone() {
            return Err(HotkeyError::NeedsModifier(key.to_string()));
        }
        Ok(Self { modifiers, key })
    }

    pub fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    pub fn key(self) -> Key {
        self.key
    }

    /// The name of every key to press, in the order they are written.
    pub fn names(self) -> Vec<String> {
        let m = self.modifiers;
        [
            (m.ctrl, "Ctrl"),
            (m.alt, "Alt"),
            (m.shift, "Shift"),
            (m.win, "Win"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_owned())
        .chain([self.key.to_string()])
        .collect()
    }
}

impl FromStr for Hotkey {
    type Err = HotkeyError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input.trim().is_empty() {
            return Err(HotkeyError::Empty);
        }

        let mut modifiers = Modifiers::default();
        let mut key = None;

        for token in input.split('+').map(str::trim) {
            if token.is_empty() {
                return Err(HotkeyError::EmptyPart);
            }
            let flag = match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Some(&mut modifiers.ctrl),
                "alt" => Some(&mut modifiers.alt),
                "shift" => Some(&mut modifiers.shift),
                "win" | "super" | "meta" => Some(&mut modifiers.win),
                _ => None,
            };
            if let Some(flag) = flag {
                if *flag {
                    return Err(HotkeyError::DuplicateModifier(token.to_owned()));
                }
                *flag = true;
                continue;
            }

            let parsed =
                Key::parse(token).ok_or_else(|| HotkeyError::UnknownKey(token.to_owned()))?;
            if key.replace(parsed).is_some() {
                return Err(HotkeyError::MultipleKeys);
            }
        }

        Hotkey::new(modifiers, key.ok_or(HotkeyError::NoKey)?)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.names().join("+"))
    }
}

impl TryFrom<String> for Hotkey {
    type Error = HotkeyError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<Hotkey> for String {
    fn from(hotkey: Hotkey) -> Self {
        hotkey.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Hotkey, HotkeyError> {
        s.parse()
    }

    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        alt: false,
        shift: false,
        win: false,
    };

    #[test]
    fn parses_common_combinations() {
        let hk = parse("Alt+F10").unwrap();
        assert!(hk.modifiers().alt && !hk.modifiers().ctrl);
        assert_eq!(hk.key(), Key::Function(10));

        let hk = parse("ctrl + shift + s").unwrap();
        assert!(hk.modifiers().ctrl && hk.modifiers().shift);
        assert_eq!(hk.key(), Key::Letter('S'));

        assert_eq!(parse("Ctrl+5").unwrap().key(), Key::Digit(5));
        assert_eq!(parse("Ctrl+0").unwrap().key(), Key::Digit(0));
        assert_eq!(parse("Alt+num0").unwrap().key(), Key::Numpad(0));
        assert_eq!(parse("Alt+`").unwrap().key(), Key::Symbol('`'));
    }

    #[test]
    fn modifier_aliases() {
        for (text, expected) in [
            ("Control+A", "Ctrl+A"),
            ("Super+A", "Win+A"),
            ("Meta+A", "Win+A"),
        ] {
            assert_eq!(parse(text).unwrap().to_string(), expected);
        }
    }

    #[test]
    fn every_key_round_trips() {
        for key in Key::all() {
            let hk = Hotkey::new(CTRL, key).unwrap();
            assert_eq!(parse(&hk.to_string()).unwrap(), hk, "{hk}");
        }
    }

    #[test]
    fn named_key_aliases() {
        for (alias, name) in [
            ("ins", "Insert"),
            ("DEL", "Delete"),
            ("pgup", "PageUp"),
            ("PgDn", "PageDown"),
            ("prtsc", "PrintScreen"),
        ] {
            assert_eq!(
                parse(&format!("Ctrl+{alias}")).unwrap().to_string(),
                format!("Ctrl+{name}")
            );
        }
    }

    #[test]
    fn keys_that_do_not_type_work_alone() {
        assert_eq!(parse("F9").unwrap().key(), Key::Function(9));
        assert_eq!(parse("f24").unwrap().key(), Key::Function(24));
        assert_eq!(parse("F12").unwrap().key(), Key::Function(12));
        assert_eq!(parse("PgUp").unwrap().key(), Key::PageUp);
        for text in ["Ins", "Del", "Home", "End", "PgDn", "PrtSc", "Pause"] {
            assert!(parse(text).unwrap().modifiers().is_empty(), "{text}");
        }
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        for text in ["S", "5", "Space", "Tab", "Up", "Num1", "-"] {
            assert!(
                matches!(parse(text), Err(HotkeyError::NeedsModifier(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn display_is_canonical() {
        let hk = parse(" shift+WIN+alt+ctrl+pgup ").unwrap();
        assert_eq!(hk.to_string(), "Ctrl+Alt+Shift+Win+PageUp");
    }

    #[test]
    fn new_rejects_keys_that_cannot_be_parsed_back() {
        for key in [
            Key::Letter('é'),
            Key::Letter('s'),
            Key::Function(99),
            Key::Digit(10),
            Key::Symbol('@'),
        ] {
            assert!(
                matches!(Hotkey::new(CTRL, key), Err(HotkeyError::UnknownKey(_))),
                "{key:?}"
            );
        }
        assert!(matches!(
            Hotkey::new(Modifiers::default(), Key::Letter('S')),
            Err(HotkeyError::NeedsModifier(_))
        ));
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(parse(""), Err(HotkeyError::Empty));
        assert_eq!(parse("   "), Err(HotkeyError::Empty));
        assert_eq!(parse("Ctrl+"), Err(HotkeyError::EmptyPart));
        assert_eq!(parse("+A"), Err(HotkeyError::EmptyPart));
        assert_eq!(parse("Ctrl++A"), Err(HotkeyError::EmptyPart));
        assert_eq!(parse("Ctrl+Alt"), Err(HotkeyError::NoKey));
        assert_eq!(parse("Ctrl+A+B"), Err(HotkeyError::MultipleKeys));
        assert!(matches!(
            parse("Ctrl+Ctrl+A"),
            Err(HotkeyError::DuplicateModifier(_))
        ));
        for text in [
            "Ctrl+Banana",
            "F0",
            "F25",
            "F01",
            "Ctrl+é",
            "Ctrl+Num10",
            "Ctrl+Num",
            "Ctrl+@",
        ] {
            assert!(
                matches!(parse(text), Err(HotkeyError::UnknownKey(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn serde_round_trip() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Wrapper {
            hotkey: Hotkey,
        }
        let value = Wrapper {
            hotkey: parse("Alt+F10").unwrap(),
        };
        let text = toml::to_string(&value).unwrap();
        assert_eq!(text.trim(), "hotkey = \"Alt+F10\"");
        assert_eq!(toml::from_str::<Wrapper>(&text).unwrap(), value);
    }
}
