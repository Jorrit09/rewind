use std::sync::Arc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::E_FAIL;
use windows::core::{Error, Result};

use super::frames::Frames;

/// The thread that hands over the last frame before the screen stood still.
pub(super) struct LateFrames {
    frames: Arc<Frames>,
    thread: Option<JoinHandle<()>>,
}

impl LateFrames {
    pub fn start(frames: Arc<Frames>) -> Result<Self> {
        let thread = std::thread::Builder::new()
            .name("capture-late-frames".to_owned())
            .spawn({
                let frames = frames.clone();
                move || frames.hand_over_late()
            })
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        Ok(Self {
            frames,
            thread: Some(thread),
        })
    }
}

impl Drop for LateFrames {
    fn drop(&mut self) {
        self.frames.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
