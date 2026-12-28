use rsmpeg::avcodec::{
    AVBSFContext, AVBSFContextUninit, AVBitStreamFilter, AVCodecParameters, AVPacket,
};
use rsmpeg::ffi;

use super::TrimError;
use super::plan::is_key;
use crate::packet;

/// The size of what comes before the sequence header in an `av1C` box.
const AV1C_FIELDS: usize = 4;
const AV1C_MARKER: u8 = 0x81;
const AV1_SEQUENCE_HEADER: u8 = 1;
const AV1_TEMPORAL_DELIMITER: u8 = 2;

/// Tells what a unit is from its first byte.
type Test = fn(u8) -> bool;

/// What a decoder needs before the first picture, as it is written between the pictures.
pub(super) fn of(codecpar: &AVCodecParameters) -> &[u8] {
    let data = packet::extradata(codecpar);
    if codecpar.codec_id == ffi::AV_CODEC_ID_AV1 && data.first() == Some(&AV1C_MARKER) {
        data.get(AV1C_FIELDS..).unwrap_or_default()
    } else {
        data
    }
}

/// Whether an AV1 packet already starts with its sequence header.
pub(super) fn is_in(codec: ffi::AVCodecID, packet: &AVPacket) -> bool {
    codec == ffi::AV_CODEC_ID_AV1 && starts_with_sequence_header(packet::bytes(packet))
}

fn starts_with_sequence_header(mut data: &[u8]) -> bool {
    loop {
        match data {
            [first, rest @ ..] if (first >> 3) & 15 == AV1_TEMPORAL_DELIMITER => {
                let extension = usize::from(first >> 2 & 1);
                let size = usize::from(first >> 1 & 1);
                data = rest.get(extension + size..).unwrap_or_default();
            }
            [first, ..] => return (first >> 3) & 15 == AV1_SEQUENCE_HEADER,
            [] => return false,
        }
    }
}

/// Whether the video can go on from this keyframe after any other picture. H.264 and HEVC also
/// have keyframes that keep counting from the pictures before them, which goes wrong there.
pub(super) fn starts_over(codecpar: &ffi::AVCodecParameters, packet: &AVPacket) -> bool {
    let configuration = packet::extradata(codecpar);
    let (size_field, is_picture, resets): (_, Test, Test) = match codecpar.codec_id {
        ffi::AV_CODEC_ID_H264 => (4, |nal| matches!(nal & 31, 1..=5), |nal| nal & 31 == 5),
        ffi::AV_CODEC_ID_HEVC => (
            21,
            |nal| (nal >> 1) & 63 < 32,
            |nal| matches!((nal >> 1) & 63, 19 | 20),
        ),
        _ => return true,
    };
    let Some(size_bytes) = configuration
        .get(size_field)
        .map(|b| usize::from(b & 3) + 1)
    else {
        return false;
    };
    units(packet::bytes(packet), size_bytes)
        .find(|nal| is_picture(*nal))
        .is_some_and(resets)
}

/// The first byte of every unit in an MP4 packet, where each has its size in front.
fn units(mut data: &[u8], size_bytes: usize) -> impl Iterator<Item = u8> {
    std::iter::from_fn(move || {
        let (size, rest) = data.split_at_checked(size_bytes)?;
        let size = size
            .iter()
            .fold(0, |size, byte| size << 8 | usize::from(*byte));
        let first = *rest.first()?;
        data = rest.get(size..).unwrap_or_default();
        Some(first)
    })
}

/// Puts the decoder configuration of copied video in front of its keyframes, since the file
/// itself describes the part that was encoded again.
pub(super) enum InFront {
    Av1(Vec<u8>),
    Filter(AVBSFContext),
}

impl InFront {
    pub fn new(
        codecpar: &AVCodecParameters,
        time_base: ffi::AVRational,
    ) -> Result<Self, TrimError> {
        let name = match codecpar.codec_id {
            ffi::AV_CODEC_ID_AV1 => return Ok(Self::Av1(of(codecpar).to_vec())),
            ffi::AV_CODEC_ID_HEVC => c"hevc_mp4toannexb",
            ffi::AV_CODEC_ID_H264 => c"h264_mp4toannexb",
            _ => return Err(TrimError::Unsupported),
        };
        let filter = AVBitStreamFilter::find_by_name(name).ok_or(TrimError::Unsupported)?;
        let mut context = AVBSFContextUninit::new(&filter);
        context.set_par_in(codecpar);
        unsafe { (*context.as_mut_ptr()).time_base_in = time_base };
        Ok(Self::Filter(context.init()?))
    }

    pub fn add(&mut self, mut packet: AVPacket) -> Result<AVPacket, TrimError> {
        match self {
            Self::Av1(header) => {
                if is_key(&packet) && !starts_with_sequence_header(packet::bytes(&packet)) {
                    packet = packet::prefixed(&packet, header)?;
                }
            }
            Self::Filter(filter) => {
                filter.send_packet(Some(&mut packet))?;
                filter.receive_packet(&mut packet)?;
            }
        }
        Ok(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_found_by_their_size() {
        let data = [0, 0, 0, 2, 0x67, 1, 0, 0, 0, 1, 0x65, 0, 0, 0, 9, 0x41];
        assert_eq!(units(&data, 4).collect::<Vec<_>>(), [0x67, 0x65, 0x41]);
        assert_eq!(units(&[0, 0, 0], 4).count(), 0);
        assert_eq!(units(&[0, 0, 0, 0], 4).count(), 0);
    }

    #[test]
    fn a_sequence_header_is_found_behind_the_temporal_delimiter() {
        let (delimiter, sequence, frame) = ([0x12, 0x00], [0x0a, 0x01, 0x00], [0x32, 0x01, 0x00]);
        assert!(starts_with_sequence_header(&sequence));
        assert!(starts_with_sequence_header(
            &[&delimiter[..], &sequence].concat()
        ));
        assert!(!starts_with_sequence_header(
            &[&delimiter[..], &frame].concat()
        ));
        assert!(!starts_with_sequence_header(&frame));
        assert!(!starts_with_sequence_header(&[]));
    }
}
