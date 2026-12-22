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
}
