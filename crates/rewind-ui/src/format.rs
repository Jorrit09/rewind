use std::path::Path;

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const STEP: f64 = 1024.0;
const SHOWN_BELOW: f64 = 1000.0;
const WHOLE_FROM: f64 = 100.0;

/// A size the way Explorer shows it: binary units, three digits at most.
pub fn size_text(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= SHOWN_BELOW && unit < UNITS.len() - 1 {
        value /= STEP;
        unit += 1;
    }
    let unit = UNITS[unit];
    if unit == UNITS[0] || value >= WHOLE_FROM {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// The letter that stands for a game or program without an icon.
pub fn letter(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// A folder that fits in about `room` letters. Leaves out folders in the middle, as the
/// drive and the last folders say the most.
pub fn short_folder(folder: &Path, room: usize) -> String {
    let full = folder.display().to_string();
    let network = if full.starts_with("\\\\") { "\\\\" } else { "" };
    let parts: Vec<&str> = full
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    if full.chars().count() <= room || parts.len() < 3 {
        return full;
    }
    let shortest = parts.len() - 1;
    (2..=shortest)
        .map(|from| format!("{network}{}\\…\\{}", parts[0], parts[from..].join("\\")))
        .find(|short| short.chars().count() <= room)
        .unwrap_or_else(|| format!("…\\{}", parts[shortest]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn sizes_read_like_explorer() {
        for (bytes, text) in [
            (0, "0 B"),
            (999, "999 B"),
            (1536, "1.5 KB"),
            (226 << 20, "226 MB"),
            (18 * GB + 2 * GB / 5, "18.4 GB"),
            (412 * GB, "412 GB"),
            (999 * GB, "999 GB"),
            (2048 * GB, "2.0 TB"),
            (u64::MAX, "16777216 TB"),
        ] {
            assert_eq!(size_text(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn long_folders_lose_their_middle() {
        for (folder, short) in [
            ("D:\\Clips", "D:\\Clips"),
            ("D:\\", "D:\\"),
            ("C:/Users/Sam/Videos/Rewind", "C:\\…\\Videos\\Rewind"),
            ("C:\\Users\\Sam\\Videos\\Rewind", "C:\\…\\Videos\\Rewind"),
            (
                "C:\\Users\\Sam\\A long folder name",
                "…\\A long folder name",
            ),
            (
                "\\\\server\\share\\games\\my clips",
                "\\\\server\\…\\my clips",
            ),
        ] {
            assert_eq!(short_folder(Path::new(folder), 20), short);
        }
    }
}
