use rewind_core::platform::{CaptureTarget, MonitorId, MonitorInfo};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, PCWSTR};

use super::CaptureError;

pub(super) struct Display {
    pub handle: HMONITOR,
    pub info: MonitorInfo,
}

pub(super) fn list() -> Vec<Display> {
    let targets = target_names();
    handles()
        .into_iter()
        .filter_map(|handle| {
            let display = describe(handle, &targets);
            if display.is_none() {
                tracing::warn!("skipping a monitor that could not be read");
            }
            display
        })
        .collect()
}

pub(super) fn resolve(target: &CaptureTarget) -> Result<HMONITOR, CaptureError> {
    let displays = list();
    let found = match target {
        CaptureTarget::Primary => displays.iter().find(|d| d.info.primary),
        CaptureTarget::Monitor(id) => displays.iter().find(|d| d.info.id == *id),
    };
    found.map(|d| d.handle).ok_or_else(|| match target {
        CaptureTarget::Primary => CaptureError::MonitorNotFound("primary".to_owned()),
        CaptureTarget::Monitor(id) => CaptureError::MonitorNotFound(id.0.clone()),
    })
}

fn handles() -> Vec<HMONITOR> {
    unsafe extern "system" fn collect(
        handle: HMONITOR,
        _: HDC,
        _: *mut RECT,
        list: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) };
        list.push(handle);
        true.into()
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut list as isize)) };
    list
}

struct TargetName {
    gdi_name: String,
    friendly_name: String,
    device_path: String,
}

fn describe(handle: HMONITOR, targets: &[TargetName]) -> Option<Display> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(handle, (&raw mut info).cast::<MONITORINFO>()) }
        .ok()
        .ok()?;
    let gdi_name = wide_to_string(&info.szDevice);

    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    unsafe {
        EnumDisplaySettingsW(
            PCWSTR(info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
        )
    }
    .ok()
    .ok()?;

    let target = targets.iter().find(|t| t.gdi_name == gdi_name);
    let id = target
        .map(|t| &t.device_path)
        .filter(|path| !path.is_empty())
        .unwrap_or(&gdi_name)
        .clone();
    let name = target
        .map(|t| t.friendly_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| gdi_name.clone());

    Some(Display {
        handle,
        info: MonitorInfo {
            id: MonitorId(id),
            name,
            width: mode.dmPelsWidth,
            height: mode.dmPelsHeight,
            refresh_rate: mode.dmDisplayFrequency,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        },
    })
}

fn target_names() -> Vec<TargetName> {
    loop {
        let (mut path_count, mut mode_count) = (0, 0);
        let sized = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if sized.is_err() {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let queried = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if queried == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if queried.is_err() {
            return Vec::new();
        }
        paths.truncate(path_count as usize);
        return paths.iter().filter_map(target_name).collect();
    }
}

fn target_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<TargetName> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            path.sourceInfo.adapterId,
            path.sourceInfo.id,
        ),
        ..Default::default()
    };
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path.targetInfo.adapterId,
            path.targetInfo.id,
        ),
        ..Default::default()
    };
    unsafe {
        if DisplayConfigGetDeviceInfo(&mut source.header) != 0
            || DisplayConfigGetDeviceInfo(&mut target.header) != 0
        {
            return None;
        }
    }
    Some(TargetName {
        gdi_name: wide_to_string(&source.viewGdiDeviceName),
        friendly_name: wide_to_string(&target.monitorFriendlyDeviceName),
        device_path: wide_to_string(&target.monitorDevicePath),
    })
}

fn header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_stop_at_the_first_nul() {
        let mut wide = [0u16; 8];
        for (slot, c) in wide.iter_mut().zip("ABC".encode_utf16()) {
            *slot = c;
        }
        assert_eq!(wide_to_string(&wide), "ABC");
        assert_eq!(wide_to_string(&[0x41, 0x42]), "AB");
        assert_eq!(wide_to_string(&[]), "");
    }
}
