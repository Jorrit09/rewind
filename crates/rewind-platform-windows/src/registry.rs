use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, KEY_READ, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::win::wide_to_string;

pub(crate) struct Key(pub HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

pub(crate) fn open(parent: HKEY, path: PCWSTR) -> Option<Key> {
    let mut key = HKEY::default();
    let status = unsafe { RegOpenKeyExW(parent, path, None, KEY_READ, &mut key) };
    (status == ERROR_SUCCESS).then_some(Key(key))
}

pub(crate) fn subkeys(key: &Key) -> Vec<HSTRING> {
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut len = u32::try_from(name.len()).unwrap_or(0);
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(HSTRING::from_wide(
            &name[..usize::try_from(len).unwrap_or(0)],
        ));
    }
    names
}

pub(crate) fn read_string(key: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut bytes = 0u32;
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || bytes < 2 {
        return None;
    }
    let mut buffer = vec![0u16; usize::try_from(bytes).ok()?.div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    Some(wide_to_string(&buffer))
}

pub(crate) fn read_dword(key: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut bytes),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

pub(crate) fn write_string(
    key: HKEY,
    subkey: PCWSTR,
    value: PCWSTR,
    data: &str,
) -> windows::core::Result<()> {
    let wide: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = u32::try_from(wide.len() * 2).map_err(|_| windows::core::Error::empty())?;
    unsafe {
        RegSetKeyValueW(
            key,
            subkey,
            value,
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            bytes,
        )
    }
    .ok()
}

/// Deletes a value; a value that is already gone is fine.
pub(crate) fn delete_value(key: HKEY, subkey: PCWSTR, value: PCWSTR) -> windows::core::Result<()> {
    match unsafe { RegDeleteKeyValueW(key, subkey, value) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        status => status.ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    use windows::core::w;

    #[test]
    fn missing_values_read_as_none() {
        let missing = w!("Software\\Rewind\\Does not exist");
        assert_eq!(read_dword(HKEY_CURRENT_USER, missing, w!("Value")), None);
        assert_eq!(read_string(HKEY_CURRENT_USER, missing, w!("Value")), None);
        assert!(open(HKEY_CURRENT_USER, missing).is_none());
    }
}
