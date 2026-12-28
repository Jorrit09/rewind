use std::mem::ManuallyDrop;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use rewind_core::platform::{AudioEvent, AudioSink, ProcessId, ProgramSound};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::{
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioClient, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
};
use windows::Win32::System::Com::BLOB;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Error, HRESULT, Interface, Ref, Result, implement};

use super::client::Client;
use super::stream::{RETRY, Started, Wait, wait};
use crate::com::Apartment;
use crate::event::OwnedEvent;

const LONGEST_ACTIVATION: Duration = Duration::from_secs(5);

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

pub(super) fn activate(sound: ProgramSound) -> Result<IAudioClient> {
    let (ProcessId(process), mode) = match sound {
        ProgramSound::Only(process) => (process, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE),
        ProgramSound::AllExcept(process) => {
            (process, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)
        }
    };
    let mut settings = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: process,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // The settings live on this stack, so Windows must not free them.
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw mut settings).cast(),
        };
    }
    let (sender, activated) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(sender).into();
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )
    }?;
    activated
        .recv_timeout(LONGEST_ACTIVATION)
        .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    let mut result = HRESULT(0);
    let mut client = None;
    unsafe { operation.GetActivateResult(&mut result, &mut client) }?;
    result.ok()?;
    client.ok_or_else(|| Error::from(E_FAIL))?.cast()
}

pub(super) fn run(
    sound: ProgramSound,
    mut sink: Box<dyn AudioSink>,
    stop: &OwnedEvent,
    started: Started,
) {
    let opened = Apartment::multi_threaded()
        .and_then(|apartment| Ok((apartment, Client::open_program(sound)?)));
    let (_apartment, client) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = started.send(Err(error.into()));
            return;
        }
    };
    let _ = started.send(Ok(()));
    let mut client = Some(client);
    let mut scratch = Vec::new();
    loop {
        let event = match &client {
            Some(client) => wait(&[stop.handle(), client.ready()], INFINITE),
            None => wait(&[stop.handle()], RETRY.as_millis() as u32),
        };
        match (event, &mut client) {
            (Wait::Signaled(0) | Wait::Failed, _) => return,
            (_, Some(open)) => {
                if let Err(error) = open.drain(&mut scratch, sink.as_mut()) {
                    tracing::warn!(%error, "the sound of a program stopped");
                    client = None;
                    sink.on_event(AudioEvent::DeviceLost);
                }
            }
            (_, None) => {
                if let Ok(fresh) = Client::open_program(sound) {
                    client = Some(fresh);
                    sink.on_event(AudioEvent::DeviceChanged);
                }
            }
        }
    }
}
