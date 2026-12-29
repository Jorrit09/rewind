use std::ffi::c_void;
use std::time::Duration;

use crate::hdr::HdrCurve;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// A decoded picture in graphics memory.
///
/// On Windows, `texture` is an `ID3D11Texture2D` in a YUV format, which may be larger than the
/// picture and may hold several; `slice` tells which one. It is only valid while the frame it
/// came from lives.
#[derive(Debug, Clone, Copy)]
pub struct GpuPicture {
    pub texture: *mut c_void,
    pub slice: u32,
    pub width: u32,
    pub height: u32,
    pub matrix: ColorMatrix,
    pub full_range: bool,
    pub hdr: Option<HdrCurve>,
    /// How often it is turned a quarter clockwise before it is shown.
    pub quarter_turns: u8,
}

/// Hands out sound in [`AudioFormat::STANDARD`](crate::audio::AudioFormat::STANDARD).
pub trait AudioFeed: Send {
    /// Fills `out`, of which the first sample is heard after `audible_in`. False when there is
    /// nothing to play until [`AudioOutput::wake`]. Called on an audio thread: never block.
    fn fill(&mut self, out: &mut [f32], audible_in: Duration) -> bool;
}

pub trait AudioOutput: Send + Sync {
    fn wake(&self);
}
