use std::ffi::OsStr;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, GetProcessTimes};

use crate::usage::ticks;

/// A helper process that Windows ends together with this one, even after a crash.
pub struct ChildProcess {
    child: Child,
    job: HANDLE,
}

// SAFETY: the job handle is owned by this value and only closed in Drop.
unsafe impl Send for ChildProcess {}

impl ChildProcess {
    pub fn start<I, S>(exe: &Path, args: I) -> io::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let job = kill_on_close_job()?;
        let child = Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                let _ = unsafe { CloseHandle(job) };
                return Err(error);
            }
        };
        let process = HANDLE(child.as_raw_handle());
        if let Err(error) = unsafe { AssignProcessToJobObject(job, process) } {
            let _ = child.kill();
            let _ = child.wait();
            let _ = unsafe { CloseHandle(job) };
            return Err(io::Error::other(error));
        }
        Ok(Self { child, job })
    }

    /// The exit code once the process has ended.
    pub fn exit_code(&mut self) -> io::Result<Option<i32>> {
        Ok(self
            .child
            .try_wait()?
            .map(|status| status.code().unwrap_or(-1)))
    }

    pub fn cpu_time(&self) -> Duration {
        let process = HANDLE(self.child.as_raw_handle());
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        match unsafe { GetProcessTimes(process, created, exited, kernel, user) } {
            Ok(()) => ticks(*kernel) + ticks(*user),
            Err(_) => Duration::ZERO,
        }
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.stop();
        let _ = unsafe { CloseHandle(self.job) };
    }
}

fn kill_on_close_job() -> io::Result<HANDLE> {
    let job = unsafe { CreateJobObjectW(None, None) }.map_err(io::Error::other)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let set = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
        )
    };
    if let Err(error) = set {
        let _ = unsafe { CloseHandle(job) };
        return Err(io::Error::other(error));
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn cmd() -> std::path::PathBuf {
        std::env::var_os("ComSpec").map_or_else(|| "cmd.exe".into(), Into::into)
    }

    #[test]
    fn reports_the_exit_code() {
        let mut child = ChildProcess::start(&cmd(), ["/c", "exit 3"]).unwrap();
        let started = Instant::now();
        let code = loop {
            if let Some(code) = child.exit_code().unwrap() {
                break code;
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(code, 3);
    }

    #[test]
    fn stopping_ends_the_process() {
        let mut child = ChildProcess::start(&cmd(), ["/c", "ping -n 30 127.0.0.1 >nul"]).unwrap();
        assert_eq!(child.exit_code().unwrap(), None);
        child.stop();
        assert!(child.exit_code().unwrap().is_some());
    }

    #[test]
    fn a_missing_program_is_an_error() {
        assert!(ChildProcess::start(Path::new(r"C:\no\such\program.exe"), ["x"]).is_err());
    }
}
