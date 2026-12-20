use std::path::PathBuf;

pub const SHRINK_ARG: &str = "--shrink";

/// How the shrink process ends, as its exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShrinkOutcome {
    Shrunk,
    NotSmaller,
    Failed,
}

impl ShrinkOutcome {
    pub const fn code(self) -> u8 {
        match self {
            Self::Shrunk => 0,
            Self::Failed => 1,
            Self::NotSmaller => 3,
        }
    }

    pub fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Shrunk,
            3 => Self::NotSmaller,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShrinkJob {
    pub input: PathBuf,
    pub output: PathBuf,
    pub max_fps: Option<u32>,
}

impl ShrinkJob {
    pub fn args(&self) -> Vec<std::ffi::OsString> {
        let mut args = vec![
            SHRINK_ARG.into(),
            self.input.clone().into_os_string(),
            self.output.clone().into_os_string(),
        ];
        args.extend(self.max_fps.map(|fps| fps.to_string().into()));
        args
    }

    pub fn from_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<Self> {
        let mut args = args.into_iter().skip(1);
        if args.next()? != SHRINK_ARG {
            return None;
        }
        let input = PathBuf::from(args.next()?);
        let output = PathBuf::from(args.next()?);
        let max_fps = match args.next() {
            Some(fps) => Some(fps.to_str()?.parse().ok().filter(|&fps| fps > 0)?),
            None => None,
        };
        (!input.as_os_str().is_empty() && !output.as_os_str().is_empty() && input != output)
            .then_some(Self {
                input,
                output,
                max_fps,
            })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_job_round_trips_through_the_arguments() {
        let job = ShrinkJob {
            input: PathBuf::from(r"C:\Clips\Game\Game 2026-12-19 14-31-47.mp4"),
            output: PathBuf::from(r"C:\Clips\Game\Game 2026-12-19 14-31-47.shrinking.mp4"),
            max_fps: None,
        };
        for job in [
            job.clone(),
            ShrinkJob {
                max_fps: Some(60),
                ..job
            },
        ] {
            let mut line = vec![OsString::from("rewind-recorder.exe")];
            line.extend(job.args());
            assert_eq!(ShrinkJob::from_args(line), Some(job));
        }
    }

    #[test]
    fn other_arguments_are_not_a_job() {
        assert_eq!(ShrinkJob::from_args(args(&["rewind.exe"])), None);
        assert_eq!(
            ShrinkJob::from_args(args(&["rewind.exe", "--restarts", "1"])),
            None
        );
        assert_eq!(
            ShrinkJob::from_args(args(&["rewind.exe", "--shrink", "a.mp4"])),
            None
        );
        assert_eq!(
            ShrinkJob::from_args(args(&["rewind.exe", "--shrink", "", "b"])),
            None
        );
        assert_eq!(
            ShrinkJob::from_args(args(&["rewind.exe", "--shrink", "a", "a"])),
            None
        );
        assert_eq!(ShrinkJob::from_args(args(&["--shrink", "a", "b"])), None);
        for fps in ["0", "fast", "-5"] {
            assert_eq!(
                ShrinkJob::from_args(args(&["rewind.exe", "--shrink", "a", "b", fps])),
                None
            );
        }
    }

    #[test]
    fn outcomes_survive_the_exit_code() {
        for outcome in [
            ShrinkOutcome::Shrunk,
            ShrinkOutcome::NotSmaller,
            ShrinkOutcome::Failed,
        ] {
            assert_eq!(ShrinkOutcome::from_code(i32::from(outcome.code())), outcome);
        }
        assert_eq!(ShrinkOutcome::from_code(-1), ShrinkOutcome::Failed);
        assert_eq!(ShrinkOutcome::from_code(2), ShrinkOutcome::Failed);
    }
}
