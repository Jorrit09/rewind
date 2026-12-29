use std::ffi::CStr;

use rewind_core::platform::GpuVendor;

use super::VideoCodec;

pub(super) struct Backend {
    pub name: &'static CStr,
    pub codec: VideoCodec,
    pub ten_bit: bool,
    pub b_frames: Option<i32>,
    /// Whether Rewind sets the most bits a second.
    pub limited: bool,
    pub options: &'static [(&'static CStr, &'static CStr)],
}

const NVENC_OPTIONS: &[(&CStr, &CStr)] = &[
    (c"preset", c"p3"),
    (c"tune", c"hq"),
    (c"rc", c"vbr"),
    (c"cq", c"18"),
    (c"spatial-aq", c"1"),
    (c"rc-lookahead", c"0"),
    (c"forced-idr", c"1"),
    (c"delay", c"0"),
    (c"highbitdepth", c"1"),
];

const AMF_OPTIONS: &[(&CStr, &CStr)] = &[
    (c"usage", c"transcoding"),
    (c"quality", c"quality"),
    (c"rc", c"qvbr"),
    (c"qvbr_quality_level", c"33"),
    (c"preanalysis", c"0"),
    (c"forced_idr", c"1"),
    (c"async_depth", c"1"),
];

const NVIDIA: &[Backend] = &[
    Backend {
        name: c"av1_nvenc",
        codec: VideoCodec::Av1,
        ten_bit: true,
        b_frames: Some(0),
        limited: true,
        options: NVENC_OPTIONS,
    },
    Backend {
        name: c"hevc_nvenc",
        codec: VideoCodec::Hevc,
        ten_bit: true,
        b_frames: Some(0),
        limited: true,
        options: NVENC_OPTIONS,
    },
];

const AMD: &[Backend] = &[
    Backend {
        name: c"av1_amf",
        codec: VideoCodec::Av1,
        ten_bit: false,
        b_frames: None,
        limited: false,
        options: AMF_OPTIONS,
    },
    Backend {
        name: c"hevc_amf",
        codec: VideoCodec::Hevc,
        ten_bit: false,
        b_frames: None,
        limited: false,
        options: AMF_OPTIONS,
    },
];

pub(super) fn backends(vendor: GpuVendor) -> &'static [Backend] {
    match vendor {
        GpuVendor::Nvidia => NVIDIA,
        GpuVendor::Amd => AMD,
        GpuVendor::Intel | GpuVendor::Other(_) => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av1_is_tried_before_hevc() {
        for vendor in [GpuVendor::Nvidia, GpuVendor::Amd] {
            let codecs: Vec<_> = backends(vendor).iter().map(|b| b.codec).collect();
            assert_eq!(codecs, [VideoCodec::Av1, VideoCodec::Hevc]);
        }
        assert!(backends(GpuVendor::Intel).is_empty());
    }

    #[test]
    fn every_backend_exists_in_ffmpeg() {
        for backend in NVIDIA.iter().chain(AMD) {
            assert!(
                rsmpeg::avcodec::AVCodec::find_encoder_by_name(backend.name).is_some(),
                "{:?}",
                backend.name
            );
        }
    }
}
