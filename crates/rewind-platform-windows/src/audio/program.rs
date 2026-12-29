use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::time::Duration;

use rewind_core::platform::{AudioEvent, AudioSink, ProcessId, ProgramSound};
use windows::Win32::Foundation::{E_ABORT, E_FAIL};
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
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Error, HRESULT, Interface, Ref, Result, implement};

use super::client::Client;
use super::stream::{Gather, RETRY, Wait, wait};
use crate::com::Apartment;
use crate::event::OwnedEvent;

const LONGEST_ACTIVATION: Duration = Duration::from_secs(5);

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated {
    done: Arc<OwnedEvent>,
    /// Windows can still read these when nobody waits for it any more.
    _settings: Box<AUDIOCLIENT_ACTIVATION_PARAMS>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        self.done.set();
        Ok(())
    }
}

/// Can take seconds; gives up when `stop` is set.
pub(super) fn activate(sound: ProgramSound, stop: &OwnedEvent) -> Result<IAudioClient> {
    let (ProcessId(process), mode) = match sound {
        ProgramSound::Only(process) => (process, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE),
        ProgramSound::AllExcept(process) => {
            (process, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)
        }
    };
    let mut settings = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: process,
                ProcessLoopbackMode: mode,
            },
        },
    });
    // The settings are not Windows' own, so it must not free them.
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw mut *settings).cast(),
        };
    }
    let done = Arc::new(OwnedEvent::new(true)?);
    let handler: IActivateAudioInterfaceCompletionHandler = Activated {
        done: Arc::clone(&done),
        _settings: settings,
    }
    .into();
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )
    }?;
    match wait(&[stop.handle(), done.handle()], LONGEST_ACTIVATION) {
        Wait::Signaled(1) => {}
        Wait::Signaled(_) => return Err(E_ABORT.into()),
        Wait::Timeout | Wait::Failed => {
            return Err(Error::new(E_FAIL, "Windows did not answer in time"));
        }
    }
    let mut result = HRESULT(0);
    let mut client = None;
    unsafe { operation.GetActivateResult(&mut result, &mut client) }?;
    result.ok()?;
    client.ok_or_else(|| Error::from(E_FAIL))?.cast()
}

pub(super) fn run(sound: ProgramSound, mut sink: Box<dyn AudioSink>, stop: &OwnedEvent) {
    let opened = Apartment::multi_threaded()
        .and_then(|apartment| Ok((apartment, Client::open_program(sound, stop)?)));
    let (_apartment, client) = match opened {
        Ok(opened) => opened,
        Err(error) if error.code() == E_ABORT => return,
        Err(error) => {
            tracing::warn!("cannot record the game apart from other sound: {error}");
            return;
        }
    };
    let mut client = Some(client);
    let mut scratch = Vec::new();
    let mut gather = Gather::default();
    loop {
        let event = match &client {
            Some(client) if !gather.resting() => {
                wait(&[stop.handle(), client.ready()], gather.timeout())
            }
            Some(_) => wait(&[stop.handle()], gather.timeout()),
            None => wait(&[stop.handle()], RETRY),
        };
        match (event, &mut client) {
            (Wait::Signaled(0) | Wait::Failed, _) => return,
            (_, Some(open)) => {
                let any = open.drain(&mut scratch, sink.as_mut());
                gather.rest_if(matches!(any, Ok(true)));
                if let Err(error) = any {
                    tracing::warn!(%error, "the sound of a program stopped");
                    client = None;
                    sink.on_event(AudioEvent::DeviceLost);
                }
            }
            (_, None) => {
                if let Ok(fresh) = Client::open_program(sound, stop) {
                    client = Some(fresh);
                    sink.on_event(AudioEvent::DeviceChanged);
                }
            }
        }
    }
}
