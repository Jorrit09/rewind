mod files;
mod idle;
mod job;
mod queue;

pub use files::{leftover_files, shrinking_path};
pub use idle::{Activity, IDLE_FOR, IdleRules, MAX_OTHER_CPU};
pub use job::{SHRINK_ARG, ShrinkJob, ShrinkOutcome};
pub use queue::{MAX_ATTEMPTS, ShrinkQueue};
