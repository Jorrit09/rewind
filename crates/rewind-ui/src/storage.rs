use crate::ui::StorageLevel;

const GB: u64 = 1 << 30;
const LOW_BELOW: u64 = 25 * GB;
const CRITICAL_BELOW: u64 = 10 * GB;

pub fn storage_level(free: u64) -> StorageLevel {
    if free < CRITICAL_BELOW {
        StorageLevel::Critical
    } else if free < LOW_BELOW {
        StorageLevel::Low
    } else {
        StorageLevel::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_sets_the_level() {
        for (free, level) in [
            (0, StorageLevel::Critical),
            (CRITICAL_BELOW - 1, StorageLevel::Critical),
            (CRITICAL_BELOW, StorageLevel::Low),
            (LOW_BELOW - 1, StorageLevel::Low),
            (LOW_BELOW, StorageLevel::Normal),
            (u64::MAX, StorageLevel::Normal),
        ] {
            assert_eq!(storage_level(free), level, "{free} bytes free");
        }
    }
}
