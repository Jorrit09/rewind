use rewind_core::platform::{AudioDevice, AudioDeviceInfo, AudioSourceKind};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, IMMEndpoint,
    MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{HSTRING, Interface};

use super::AudioError;

pub(super) fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(super) fn flow(kind: AudioSourceKind) -> EDataFlow {
    match kind {
        AudioSourceKind::SystemOutput => eRender,
        AudioSourceKind::Microphone => eCapture,
    }
}

pub(super) fn list(
    enumerator: &IMMDeviceEnumerator,
    kind: AudioSourceKind,
) -> Result<Vec<AudioDeviceInfo>, AudioError> {
    let default = default_id(enumerator, kind);
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow(kind), DEVICE_STATE_ACTIVE) }?;
    let count = unsafe { collection.GetCount() }?;
    let mut devices = Vec::new();
    for index in 0..count {
        let device = unsafe { collection.Item(index) }?;
        match (id(&device), name(&device)) {
            (Ok(id), Ok(name)) => devices.push(AudioDeviceInfo {
                is_default: default.as_deref() == Some(id.as_str()),
                id,
                name,
            }),
            (Err(error), _) | (_, Err(error)) => {
                tracing::warn!(%error, "skipping unreadable audio device");
            }
        }
    }
    Ok(devices)
}

pub(super) fn resolve(
    enumerator: &IMMDeviceEnumerator,
    kind: AudioSourceKind,
    device: &AudioDevice,
) -> Result<(IMMDevice, String), AudioError> {
    let endpoint = match device {
        AudioDevice::Default => unsafe { enumerator.GetDefaultAudioEndpoint(flow(kind), eConsole) }
            .map_err(|error| match error.code() {
                code if code == ERROR_NOT_FOUND.to_hresult() => AudioError::NoDefaultDevice,
                _ => error.into(),
            })?,
        AudioDevice::Id(id) => {
            let not_found = || AudioError::DeviceNotFound(id.clone());
            let device =
                unsafe { enumerator.GetDevice(&HSTRING::from(id.as_str())) }.map_err(|error| {
                    match error.code() {
                        code if code == ERROR_NOT_FOUND.to_hresult() => not_found(),
                        _ => error.into(),
                    }
                })?;
            let endpoint: IMMEndpoint = device.cast()?;
            if unsafe { endpoint.GetDataFlow() }? != flow(kind) {
                return Err(not_found());
            }
            if unsafe { device.GetState() }? != DEVICE_STATE_ACTIVE {
                return Err(AudioError::DeviceUnavailable(id.clone()));
            }
            device
        }
    };
    let id = id(&endpoint)?;
    Ok((endpoint, id))
}

fn default_id(enumerator: &IMMDeviceEnumerator, kind: AudioSourceKind) -> Option<String> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow(kind), eConsole) }.ok()?;
    id(&device).ok()
}

fn id(device: &IMMDevice) -> windows::core::Result<String> {
    let raw = unsafe { device.GetId() }?;
    let id = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0 as *const _)) };
    id.map_err(|_| windows::Win32::Foundation::E_INVALIDARG.into())
}

fn name(device: &IMMDevice) -> windows::core::Result<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }?;
    let value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }?;
    Ok(value.to_string())
}
