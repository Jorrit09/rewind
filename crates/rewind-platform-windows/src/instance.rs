use std::time::Duration;

use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::HSTRING;

use crate::win::OwnedHandle;

pub struct InstanceLock(OwnedHandle);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

pub fn single_instance(name: &str, wait: Duration) -> windows::core::Result<Option<InstanceLock>> {
    let name = HSTRING::from(format!("Local\\{name}"));
    let mutex = OwnedHandle(unsafe { CreateMutexW(None, false, &name) }?);
    let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    match unsafe { WaitForSingleObject(mutex.0, millis) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(InstanceLock(mutex))),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(windows::core::Error::from_thread()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let name = format!("RewindTest-{}", std::process::id());
        let first = single_instance(&name, Duration::ZERO).unwrap();
        assert!(first.is_some());
        let second = std::thread::spawn({
            let name = name.clone();
            move || single_instance(&name, Duration::ZERO).unwrap().is_some()
        });
        assert!(!second.join().unwrap());
        drop(first);
        let third =
            std::thread::spawn(move || single_instance(&name, Duration::ZERO).unwrap().is_some());
        assert!(third.join().unwrap());
    }
}
