use std::path::{Path, PathBuf};

use tracing::level_filters::LevelFilter;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{InitError, RollingFileAppender, Rotation};

const MAX_LOG_FILES: usize = 5;

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("cannot create log folder {path}: {source}")]
    Folder {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot create log files in {path}: {source}")]
    Appender { path: PathBuf, source: InitError },
    #[error("logging is already initialized")]
    AlreadyInitialized,
}

/// Keep the returned guard alive until exit; dropping it flushes and stops logging.
pub fn init(dir: &Path, file_prefix: &str) -> Result<WorkerGuard, LogError> {
    std::fs::create_dir_all(dir).map_err(|source| LogError::Folder {
        path: dir.to_owned(),
        source,
    })?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(file_prefix)
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(dir)
        .map_err(|source| LogError::Appender {
            path: dir.to_owned(),
            source,
        })?;

    let (writer, guard) = tracing_appender::non_blocking(appender);
    let level = if cfg!(debug_assertions) {
        LevelFilter::DEBUG
    } else {
        LevelFilter::INFO
    };

    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_max_level(level)
        .try_init()
        .map_err(|_| LogError::AlreadyInitialized)?;

    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_into_a_new_folder_and_only_initializes_once() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("does").join("not").join("exist");
        let guard = init(&logs, "test").unwrap();
        tracing::info!("hello");
        drop(guard);

        let files: Vec<_> = std::fs::read_dir(&logs).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(text.contains("hello"));
        assert!(matches!(
            init(&logs, "test"),
            Err(LogError::AlreadyInitialized)
        ));
    }

    #[test]
    fn folder_that_is_a_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("logs");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(init(&file, "test"), Err(LogError::Folder { .. })));
    }
}
