use std::path::PathBuf;

const APP_DIR: &str = "Rewind";

pub fn app_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_DIR)
}

pub fn config_file() -> PathBuf {
    app_data_dir().join("config.toml")
}

pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

pub fn default_output_dir() -> PathBuf {
    dirs::video_dir().map_or_else(
        || app_data_dir().join("Clips"),
        |videos| videos.join(APP_DIR),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_paths_are_absolute_and_inside_rewind_folders() {
        for path in [
            app_data_dir(),
            config_file(),
            logs_dir(),
            default_output_dir(),
        ] {
            assert!(path.is_absolute(), "{}", path.display());
            assert_eq!(
                path.iter().filter(|part| *part == APP_DIR).count(),
                1,
                "{}",
                path.display()
            );
        }
    }
}
