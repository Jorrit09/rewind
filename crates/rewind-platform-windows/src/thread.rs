use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

pub fn enter_background_mode() {
    if let Err(error) =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
    {
        tracing::warn!("cannot lower the thread priority: {error}");
    }
}
