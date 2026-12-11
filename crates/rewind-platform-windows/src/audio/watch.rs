use std::sync::Arc;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, eConsole,
};
use windows::core::{PCWSTR, Result, implement};

use crate::event::OwnedEvent;

pub(super) struct DefaultWatch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DefaultWatch {
    pub fn start(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        changed: Arc<OwnedEvent>,
    ) -> Result<Self> {
        let client: IMMNotificationClient = Notifier { flow, changed }.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Self {
            enumerator: enumerator.clone(),
            client,
        })
    }
}

impl Drop for DefaultWatch {
    fn drop(&mut self) {
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

#[implement(IMMNotificationClient)]
struct Notifier {
    flow: EDataFlow,
    changed: Arc<OwnedEvent>,
}

impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == self.flow && role == eConsole {
            self.changed.set();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}
