use std::ffi::CStr;
use std::ops::{Deref, DerefMut};
use std::ptr;

use rsmpeg::avformat::AVFormatContextOutput;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

/// An MP4 on disk. rsmpeg panics when a file of its own does not close well, such as on a full
/// disk, so this one opens and closes it.
pub(crate) struct Mp4File {
    context: AVFormatContextOutput,
    io: *mut ffi::AVIOContext,
}

impl Mp4File {
    pub fn create(path: &CStr) -> Result<Self, RsmpegError> {
        let mut context = AVFormatContextOutput::builder()
            .format_name(c"mp4")
            .build()?;
        let mut io = ptr::null_mut();
        check(unsafe { ffi::avio_open(&mut io, path.as_ptr(), ffi::AVIO_FLAG_WRITE as i32) })?;
        unsafe {
            let raw = context.as_mut_ptr();
            (*raw).url = ffi::av_strdup(path.as_ptr());
            (*raw).pb = io;
        }
        Ok(Self { context, io })
    }

    pub fn close(mut self) -> Result<(), RsmpegError> {
        check(self.release())
    }

    fn release(&mut self) -> i32 {
        unsafe {
            (*self.context.as_mut_ptr()).pb = ptr::null_mut();
            ffi::avio_closep(&mut self.io)
        }
    }
}

impl Drop for Mp4File {
    fn drop(&mut self) {
        self.release();
    }
}

impl Deref for Mp4File {
    type Target = AVFormatContextOutput;

    fn deref(&self) -> &Self::Target {
        &self.context
    }
}

impl DerefMut for Mp4File {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.context
    }
}

fn check(code: i32) -> Result<(), RsmpegError> {
    if code < 0 {
        return Err(RsmpegError::AVError(code));
    }
    Ok(())
}
