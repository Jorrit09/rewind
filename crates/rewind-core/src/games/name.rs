const ENGINE_SUFFIXES: [&str; 6] = [
    "-win64-shipping",
    "-wingdk-shipping",
    "-shipping",
    "_x64",
    "-x64",
    "_dx12",
];

/// Makes a readable name from a program file name when nothing better is known:
/// `GenshinImpact` becomes `Genshin Impact`.
pub fn from_file_stem(file_stem: &str) -> String {
    let lower = file_stem.to_lowercase();
    let cut = ENGINE_SUFFIXES
        .iter()
        .find(|suffix| lower.ends_with(*suffix))
        .map_or(file_stem.len(), |suffix| file_stem.len() - suffix.len());
    let stem = file_stem.get(..cut).unwrap_or(file_stem);

    let chars: Vec<char> = stem.chars().collect();
    let mut name = String::with_capacity(stem.len() + 4);
    for (index, &c) in chars.iter().enumerate() {
        if matches!(c, '_' | '-' | '.') {
            name.push(' ');
            continue;
        }
        let previous = index.checked_sub(1).map(|i| chars[i]);
        let next = chars.get(index + 1).copied();
        let starts_word = c.is_uppercase()
            && previous.is_some_and(|p| {
                p.is_lowercase() || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
            });
        if starts_word {
            name.push(' ');
        }
        name.push(c);
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        file_stem.to_owned()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_joined_words() {
        assert_eq!(from_file_stem("GenshinImpact"), "Genshin Impact");
        assert_eq!(from_file_stem("ArkAscended"), "Ark Ascended");
        assert_eq!(from_file_stem("HTMLGame"), "HTML Game");
        assert_eq!(from_file_stem("my_cool-game"), "my cool game");
    }

    #[test]
    fn keeps_names_that_are_fine() {
        assert_eq!(from_file_stem("GTA5"), "GTA5");
        assert_eq!(from_file_stem("eldenring"), "eldenring");
        assert_eq!(from_file_stem("NBA2K25"), "NBA2K25");
        assert_eq!(from_file_stem("Rocket League"), "Rocket League");
    }

    #[test]
    fn drops_engine_build_suffixes() {
        assert_eq!(
            from_file_stem("FortniteClient-Win64-Shipping"),
            "Fortnite Client"
        );
        assert_eq!(from_file_stem("ARK-WinGDK-Shipping"), "ARK");
        assert_eq!(from_file_stem("Game_x64"), "Game");
    }

    #[test]
    fn never_returns_nothing() {
        assert_eq!(from_file_stem("___"), "___");
        assert_eq!(from_file_stem("-Shipping"), "-Shipping");
        assert_eq!(from_file_stem("Ünïcode"), "Ünïcode");
    }
}
