use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;

/// A copy of `layout` that the receiving frame or codec context owns. rsmpeg's `Clone` copies
/// into uninitialised memory, which FFmpeg frees first, so it can corrupt the heap.
pub(crate) fn copy(layout: &ffi::AVChannelLayout) -> Result<ffi::AVChannelLayout, RsmpegError> {
    let mut copy = unsafe { std::mem::zeroed::<ffi::AVChannelLayout>() };
    match unsafe { ffi::av_channel_layout_copy(&raw mut copy, layout) } {
        0 => Ok(copy),
        error => Err(RsmpegError::AVError(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsmpeg::avutil::AVChannelLayout;

    #[test]
    fn a_copy_keeps_the_channels() {
        let stereo = AVChannelLayout::from_nb_channels(2);
        let mut copy = copy(&stereo).unwrap();
        assert_eq!(copy.nb_channels, 2);
        assert_eq!(copy.order, stereo.order);
        unsafe { ffi::av_channel_layout_uninit(&raw mut copy) };
    }
}
