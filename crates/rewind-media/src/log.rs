use rsmpeg::ffi;

/// Shows only FFmpeg's errors, not its warnings about files it still reads fine.
pub fn quiet_ffmpeg_logs() {
    unsafe { ffi::av_log_set_level(ffi::AV_LOG_ERROR as i32) };
}
