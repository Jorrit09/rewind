use std::ffi::CStr;
use std::ptr;

use rsmpeg::avcodec::AVCodecContext;
use rsmpeg::avutil::AVDictionary;
use rsmpeg::error::{Result, RsmpegError};
use rsmpeg::ffi;

/// Opens a codec with options and returns the ones it did not use.
///
/// `AVCodecContext::open` frees the options twice when the codec does not open: FFmpeg has
/// already replaced them by then.
pub(crate) fn open_with(
    context: &mut AVCodecContext,
    options: &[(&CStr, &CStr)],
) -> Result<Option<AVDictionary>> {
    let mut dict = options
        .iter()
        .fold(None::<AVDictionary>, |dict, (key, value)| {
            Some(match dict {
                Some(dict) => dict.set(key, value, 0),
                None => AVDictionary::new(key, value, 0),
            })
        })
        .map_or(ptr::null_mut(), |dict| dict.into_raw().as_ptr());
    let result =
        unsafe { ffi::avcodec_open2(context.as_mut_ptr(), ptr::null_mut(), &raw mut dict) };
    let unused = ptr::NonNull::new(dict).map(|dict| unsafe { AVDictionary::from_raw(dict) });
    if result < 0 {
        return Err(RsmpegError::AVError(result));
    }
    Ok(unused)
}

#[cfg(test)]
mod tests {
    use rsmpeg::avcodec::AVCodec;

    use super::*;

    #[test]
    fn a_codec_that_does_not_open_leaves_memory_intact() {
        let codec = AVCodec::find_encoder(ffi::AV_CODEC_ID_AAC).unwrap();
        for _ in 0..200 {
            let mut without_sample_rate = AVCodecContext::new(&codec);
            let options = [(c"threads", c"1"), (c"unknown", c"1")];
            assert!(open_with(&mut without_sample_rate, &options).is_err());
        }
    }
}
