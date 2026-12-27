use std::time::Duration;

use windows::Win32::Foundation::{HLOCAL, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{HSTRING, w};

use crate::win::OwnedHandle;

pub struct InstanceLock(OwnedHandle);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

pub fn single_instance(name: &str, wait: Duration) -> windows::core::Result<Option<InstanceLock>> {
    let mutex = OwnedHandle(create_shared_mutex(&mutex_name(name))?);
    let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    match unsafe { WaitForSingleObject(mutex.0, millis) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(InstanceLock(mutex))),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(windows::core::Error::from_thread()),
    }
}

/// Makes `instance_running` true for `name`, for as long as anyone holds one.
pub(crate) struct Presence(#[expect(dead_code)] OwnedHandle);

impl Presence {
    pub fn announce(name: &str) -> windows::core::Result<Self> {
        create_shared_mutex(&mutex_name(name)).map(|mutex| Self(OwnedHandle(mutex)))
    }
}

pub fn instance_running(name: &str) -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &mutex_name(name)) }
        .map(OwnedHandle)
        .is_ok()
}

fn mutex_name(name: &str) -> HSTRING {
    HSTRING::from(format!("Local\\{name}"))
}

/// A Rewind that autostart runs with admin rights creates the mutex. Without this
/// descriptor a normal start or the uninstaller could not open it to see that Rewind
/// runs: it gives the signed-in user full access at medium integrity.
fn create_shared_mutex(
    name: &HSTRING,
) -> windows::core::Result<windows::Win32::Foundation::HANDLE> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;GA;;;IU)(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;ME)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let mutex = unsafe { CreateMutexW(Some(&attributes), false, name) };
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    mutex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let name = format!("RewindTest-{}", std::process::id());
        let first = single_instance(&name, Duration::ZERO).unwrap();
        assert!(first.is_some());
        assert!(instance_running(&name));
        let second = std::thread::spawn({
            let name = name.clone();
            move || single_instance(&name, Duration::ZERO).unwrap().is_some()
        });
        assert!(!second.join().unwrap());
        drop(first);
        let third = std::thread::spawn({
            let name = name.clone();
            move || single_instance(&name, Duration::ZERO).unwrap().is_some()
        });
        assert!(third.join().unwrap());
        assert!(!instance_running(&name));
    }

    #[test]
    fn a_presence_lasts_until_the_last_one_is_gone() {
        let name = format!("RewindTestPresence-{}", std::process::id());
        let first = Presence::announce(&name).unwrap();
        let second = Presence::announce(&name).unwrap();
        drop(first);
        assert!(instance_running(&name));
        drop(second);
        assert!(!instance_running(&name));
    }
}
