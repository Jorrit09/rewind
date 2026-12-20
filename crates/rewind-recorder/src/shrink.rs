use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use rewind_core::shrink::{ShrinkJob, ShrinkOutcome};
use rewind_core::{log, paths};
use rewind_media::{ShrinkSettings, shrink, verify};
use rewind_platform_windows::enter_idle_process_mode;

static NEVER_STOP: AtomicBool = AtomicBool::new(false);
const MIN_SAVING_PERCENT: u64 = 10;

/// Runs as a child process of the recorder; the recorder stops it by ending the process.
pub fn run(job: &ShrinkJob) -> ExitCode {
    let _log_guard = log::init(&paths::logs_dir(), "shrink").ok();
    enter_idle_process_mode();
    let outcome = shrink_one(job);
    if outcome != ShrinkOutcome::Shrunk {
        let _ = std::fs::remove_file(&job.output);
    }
    ExitCode::from(outcome.code())
}

fn shrink_one(job: &ShrinkJob) -> ShrinkOutcome {
    if let Err(error) = shrink(
        &job.input,
        &job.output,
        ShrinkSettings {
            max_fps: job.max_fps,
            ..ShrinkSettings::STANDARD
        },
        &NEVER_STOP,
    )
    .and_then(|()| verify(&job.input, &job.output))
    {
        tracing::error!(input = %job.input.display(), "cannot shrink the clip: {error}");
        return ShrinkOutcome::Failed;
    }
    let size = |path: &std::path::Path| std::fs::metadata(path).map(|m| m.len()).ok();
    match (size(&job.input), size(&job.output)) {
        (Some(before), Some(after)) if worth_it(before, after) => {
            tracing::info!(input = %job.input.display(), before, after, "clip shrunk");
            ShrinkOutcome::Shrunk
        }
        (before, after) => {
            tracing::info!(input = %job.input.display(), ?before, ?after, "the shrunk clip is not clearly smaller");
            ShrinkOutcome::NotSmaller
        }
    }
}

fn worth_it(before: u64, after: u64) -> bool {
    after < before && after.saturating_mul(100) <= before.saturating_mul(100 - MIN_SAVING_PERCENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_saving_replaces_the_clip() {
        assert!(worth_it(1000, 500));
        assert!(worth_it(1000, 900));
        assert!(!worth_it(1000, 901));
        assert!(!worth_it(1000, 1200));
        assert!(!worth_it(0, 0));
    }
}
