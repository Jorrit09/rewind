use std::path::Path;
use std::{fs, io};

use crate::update::version_code;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub title: String,
    pub text: String,
}

/// The changes of `version`, once: a version that was shown or freshly installed gives none.
pub fn take_unseen(
    seen_file: &Path,
    changelog: &str,
    version: &str,
) -> io::Result<Option<Vec<Change>>> {
    let changes = changes(changelog, version);
    if changes.is_empty() || !is_newer(version, fs::read_to_string(seen_file).ok().as_deref()) {
        return Ok(None);
    }
    mark_seen(seen_file, version)?;
    Ok(Some(changes))
}

pub fn mark_seen(seen_file: &Path, version: &str) -> io::Result<()> {
    if let Some(folder) = seen_file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(seen_file, version)
}

fn is_newer(version: &str, seen: Option<&str>) -> bool {
    let seen = seen.and_then(|seen| version_code(seen.trim()));
    version_code(version).is_some_and(|version| seen.is_none_or(|seen| version > seen))
}

/// Reads the list items under the heading of `version`, written as `- **Title** Text.`
fn changes(changelog: &str, version: &str) -> Vec<Change> {
    changelog
        .lines()
        .skip_while(|line| line.strip_prefix("## ").map(str::trim) != Some(version))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("- "))
        .map(change)
        .collect()
}

fn change(item: &str) -> Change {
    let (title, text) = item
        .strip_prefix("**")
        .and_then(|item| item.split_once("**"))
        .unwrap_or(("", item));
    let plain = |text: &str| text.trim().replace('`', "");
    Change {
        title: plain(title),
        text: plain(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\r\n\r\n## 0.5.0\r\n\r\nAn intro.\r\n\r\n\
        - **Rename clips** Give a clip a name.\r\n- Reads `fps` again.\r\n\r\n\
        ## 0.4.2\r\n\r\n- Older.\r\n";

    #[test]
    fn reads_only_the_items_of_one_version() {
        let found = changes(CHANGELOG, "0.5.0");
        let expected = [
            ("Rename clips", "Give a clip a name."),
            ("", "Reads fps again."),
        ];
        let found: Vec<_> = found.iter().map(|c| (&*c.title, &*c.text)).collect();
        assert_eq!(found, expected);
        assert!(changes(CHANGELOG, "0.5").is_empty());
        assert!(changes(CHANGELOG, "0.6.0").is_empty());
    }

    #[test]
    fn shows_a_version_once_and_never_an_older_one() {
        let folder = tempfile::tempdir().unwrap();
        let seen = folder.path().join("Rewind").join("seen-version");
        let shown = |version| {
            take_unseen(&seen, CHANGELOG, version)
                .unwrap()
                .is_some_and(|changes| !changes.is_empty())
        };
        assert!(!shown("0.6.0"));
        assert!(shown("0.4.2"));
        assert!(!shown("0.4.2"));
        assert!(shown("0.5.0"));
        assert!(!shown("0.5.0"));
        assert!(!shown("0.4.2"));
    }

    #[test]
    fn stays_quiet_after_a_fresh_install() {
        let folder = tempfile::tempdir().unwrap();
        let seen = folder.path().join("seen-version");
        mark_seen(&seen, "0.5.0").unwrap();
        assert_eq!(take_unseen(&seen, CHANGELOG, "0.5.0").unwrap(), None);
    }
}
