#![cfg(windows)]

use rewind_core::platform::{Capture, CaptureOptions, CaptureTarget, MonitorId};
use rewind_platform_windows::WgcCapture;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// Alone in its process, as any other thread using COM would hide the problem.
#[test]
fn capture_starts_again_after_every_thread_left_com() {
    for _ in 0..3 {
        std::thread::spawn(|| {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
            let nowhere = CaptureTarget::Monitor(MonitorId("nowhere".to_owned()));
            let started =
                WgcCapture::default().start(&nowhere, CaptureOptions::default(), Box::new(|_| {}));
            assert!(started.is_err());
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
