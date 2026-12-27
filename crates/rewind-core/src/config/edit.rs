use toml::{Table, Value};
use toml_edit::{DocumentMut, Item};

use super::Config;

/// The settings file with the settings of `after`, keeping every note and unknown setting in it.
pub(super) fn edited(text: &str, before: &Config, after: &Config) -> Result<String, String> {
    let before = settings(before)?;
    let after = settings(after)?;
    let mut text = text.to_owned();
    for (key, value) in &after {
        if before.get(key) != Some(value) {
            text = set(&text, key, value)?;
        }
    }
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        text = remove(&text, key)?;
    }
    Ok(text)
}

fn settings(config: &Config) -> Result<Table, String> {
    Table::try_from(config).map_err(|e| e.to_string())
}

fn set(text: &str, key: &str, value: &Value) -> Result<String, String> {
    let mut document = parse(text)?;
    let line = one_setting(key, value)?;
    if !document.contains_key(key)
        && !value.is_table()
        && let Some(filled) = with_line(text, key, true, |_| line.trim_end().to_owned())
        && read(&filled, key).as_ref() == Some(value)
    {
        return Ok(filled);
    }
    if value.is_table() && !document.contains_key(key) {
        return with_table(text, key, line.trim_end());
    }
    if let Value::Table(wanted) = value
        && let Some(Value::Table(current)) = read(text, key)
        && let Some(table) = document.get_mut(key).and_then(Item::as_table_like_mut)
    {
        for name in current.keys().filter(|name| !wanted.contains_key(*name)) {
            table.remove(name);
        }
        for (name, value) in wanted {
            if current.get(name) != Some(value) {
                let new = item(name, value, table.get(name))?;
                match table.get_mut(name) {
                    Some(old) => *old = new,
                    None => {
                        table.insert(name, new);
                    }
                }
            }
        }
        return Ok(document.to_string());
    }
    document[key] = item(key, value, document.get(key))?;
    Ok(document.to_string())
}

/// Adds a table in the place of its example, or at the end when settings follow the example,
/// as those would become part of the table.
fn with_table(text: &str, key: &str, table: &str) -> Result<String, String> {
    let example = format!("[{key}]");
    let place = text.split_inclusive('\n').scan(0, |start, line| {
        let from = *start;
        *start += line.len();
        Some((from, line.trim_end()))
    });
    for (start, line) in place {
        let is_example = line.strip_prefix('#').is_some_and(|l| l.trim() == example);
        if is_example {
            let end = start + line.len();
            let filled = format!("{}{table}{}", &text[..start], &text[end..]);
            if without(&filled, key).is_some_and(|rest| Some(rest) == without(text, key)) {
                return Ok(filled);
            }
        }
    }
    Ok(format!("{}\n\n{table}\n", text.trim_end())
        .trim_start()
        .to_owned())
}

fn without(text: &str, key: &str) -> Option<Table> {
    let mut table = text.parse::<Table>().ok()?;
    table.remove(key);
    Some(table)
}

fn item(key: &str, value: &Value, old: Option<&Item>) -> Result<Item, String> {
    let mut item = parse(&one_setting(key, value)?)?
        .remove(key)
        .ok_or_else(|| format!("cannot write `{key}`"))?;
    if let (Some(old), Some(new)) = (old.and_then(Item::as_value), item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    Ok(item)
}

fn remove(text: &str, key: &str) -> Result<String, String> {
    if let Some(noted) = with_line(text, key, false, |line| format!("# {line}"))
        && parse(&noted).is_ok_and(|document| !document.contains_key(key))
    {
        return Ok(noted);
    }
    let mut document = parse(text)?;
    // The notes above a table belong to its header, so that stays.
    match document.get_mut(key).and_then(Item::as_table_mut) {
        Some(table) => table.clear(),
        None => {
            document.remove(key);
        }
    }
    Ok(document.to_string())
}

/// Replaces the first line that sets `key`, or the first example of it when `example`.
fn with_line(
    text: &str,
    key: &str,
    example: bool,
    replace: impl FnOnce(&str) -> String,
) -> Option<String> {
    let mut start = 0;
    for full in text.split_inclusive('\n') {
        let line = full.trim_end_matches(['\r', '\n']);
        let setting = if example {
            line.trim_start().strip_prefix('#')
        } else {
            Some(line)
        };
        let sets_key = setting
            .and_then(|s| s.trim_start().strip_prefix(key))
            .is_some_and(|rest| rest.trim_start().starts_with('='));
        if sets_key {
            let end = start + line.len();
            return Some(format!(
                "{}{}{}",
                &text[..start],
                replace(line),
                &text[end..]
            ));
        }
        start += full.len();
    }
    None
}

fn one_setting(key: &str, value: &Value) -> Result<String, String> {
    let table: Table = [(key.to_owned(), value.clone())].into_iter().collect();
    toml::to_string(&table).map_err(|e| e.to_string())
}

fn read(text: &str, key: &str) -> Option<Value> {
    text.parse::<Table>().ok()?.remove(key)
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Fps;

    #[test]
    fn a_list_of_games_keeps_its_notes_and_order() {
        let text = "fps = 60\n\n[games]\n# played on fridays\n\"B.exe\" = \"Bee\" # best\n\"A.exe\" = \"Aye\"\n";
        let before: Config = toml::from_str(text).unwrap();
        let mut after = before.clone();
        after.add_game("C.exe", "Sea");
        after.add_game("B.exe", "Bumble");
        after.remove_game("A.exe");
        assert_eq!(
            edited(text, &before, &after).unwrap(),
            "fps = 60\n\n[games]\n# played on fridays\n\"B.exe\" = \"Bumble\" # best\n\"C.exe\" = \"Sea\"\n"
        );
    }

    #[test]
    fn the_first_game_and_the_last_one_leave_a_file_that_loads() {
        let text = include_str!("template.toml");
        let before = Config::default();
        let mut after = before.clone();
        after.add_game("My Game.exe", "It's \"mine\"");
        let added = edited(text, &before, &after).unwrap();
        assert_eq!(toml::from_str::<Config>(&added).unwrap(), after);
        assert!(added.contains("and its name.\n[games]\n\"My Game.exe\" = "));
        let mut later = after.clone();
        later.fps = Fps::Fixed(60);
        let both = edited(&added, &after, &later).unwrap();
        assert_eq!(toml::from_str::<Config>(&both).unwrap(), later);
        let removed = edited(&added, &after, &before).unwrap();
        assert_eq!(toml::from_str::<Config>(&removed).unwrap(), before);
        assert!(removed.contains("and its name.\n[games]\n"));
        let again = edited(&removed, &before, &after).unwrap();
        assert_eq!(again, added);
    }

    #[test]
    fn a_table_never_swallows_settings_that_follow_its_example() {
        let before: Config = toml::from_str("fps = 60\n").unwrap();
        let mut after = before.clone();
        after.add_game("A.exe", "Aye");
        let text = "# [games]\n# \"X.exe\" = \"X\"\nfps = 60\n";
        let added = edited(text, &before, &after).unwrap();
        assert_eq!(added, format!("{text}\n[games]\n\"A.exe\" = \"Aye\"\n"));
        let empty = edited("", &Config::default(), &{
            let mut config = Config::default();
            config.add_game("A.exe", "Aye");
            config
        });
        assert_eq!(empty.unwrap(), "[games]\n\"A.exe\" = \"Aye\"\n");
    }
}
