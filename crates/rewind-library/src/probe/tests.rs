use std::fs;
use std::path::PathBuf;

use super::*;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut data = u32::try_from(body.len() + 8)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    data.extend_from_slice(kind);
    data.extend_from_slice(body);
    data
}

fn full_box(version: u8, rest: &[u8]) -> Vec<u8> {
    let mut data = vec![version, 0, 0, 0];
    data.extend_from_slice(rest);
    data
}

fn header_v0(timescale: u32, units: u32) -> Vec<u8> {
    let mut rest = vec![0; 8];
    rest.extend_from_slice(&timescale.to_be_bytes());
    rest.extend_from_slice(&units.to_be_bytes());
    full_box(0, &rest)
}

fn header_v1(timescale: u32, units: u64) -> Vec<u8> {
    let mut rest = vec![0; 16];
    rest.extend_from_slice(&timescale.to_be_bytes());
    rest.extend_from_slice(&units.to_be_bytes());
    full_box(1, &rest)
}

fn video_trak(
    codec: &[u8; 4],
    width: u16,
    height: u16,
    mdhd: Vec<u8>,
    samples: u32,
    gap: u32,
) -> Vec<u8> {
    let mut entry = vec![0; 24];
    entry.extend_from_slice(&width.to_be_bytes());
    entry.extend_from_slice(&height.to_be_bytes());
    entry.extend_from_slice(&[0; 50]);
    let mut stsd = full_box(0, &1u32.to_be_bytes());
    stsd.extend(mp4_box(codec, &entry));
    let mut stts = full_box(0, &1u32.to_be_bytes());
    stts.extend_from_slice(&samples.to_be_bytes());
    stts.extend_from_slice(&gap.to_be_bytes());
    let stbl = [mp4_box(b"stsd", &stsd), mp4_box(b"stts", &stts)].concat();
    let minf = mp4_box(b"stbl", &stbl);
    let mut hdlr = full_box(0, &[0; 4]);
    hdlr.extend_from_slice(b"vide");
    hdlr.extend_from_slice(&[0; 13]);
    let mdia = [
        mp4_box(b"mdhd", &mdhd),
        mp4_box(b"hdlr", &hdlr),
        mp4_box(b"minf", &minf),
    ]
    .concat();
    mp4_box(b"trak", &mp4_box(b"mdia", &mdia))
}

fn sound_trak() -> Vec<u8> {
    let mut hdlr = full_box(0, &[0; 4]);
    hdlr.extend_from_slice(b"soun");
    let mdia = [
        mp4_box(b"mdhd", &header_v0(48_000, 48_000)),
        mp4_box(b"hdlr", &hdlr),
    ]
    .concat();
    mp4_box(b"trak", &mp4_box(b"mdia", &mdia))
}

fn write(dir: &tempfile::TempDir, name: &str, data: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, data).unwrap();
    path
}

#[test]
fn reads_an_av1_clip() {
    let video = probe(&fixture("av1-60fps.mp4")).unwrap();
    assert_eq!(video.codec, Codec::Av1);
    assert_eq!((video.width, video.height), (160, 90));
    assert!((video.fps - 60.0).abs() < 0.5, "{}", video.fps);
    assert!((video.duration.as_secs_f64() - 1.0).abs() < 0.05);
}

#[test]
fn reads_a_hevc_clip_with_reserved_space_before_the_data() {
    let video = probe(&fixture("hevc-30fps-reserved.mp4")).unwrap();
    assert_eq!(video.codec, Codec::Hevc);
    assert_eq!((video.width, video.height), (128, 72));
    assert!((video.fps - 30.0).abs() < 0.5, "{}", video.fps);
    assert!((video.duration.as_secs_f64() - 2.0).abs() < 0.05);
}

#[test]
fn finds_moov_after_the_media_data_and_skips_other_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let moov = [
        mp4_box(b"mvhd", &header_v0(1000, 45_000)),
        sound_trak(),
        video_trak(
            b"av01",
            3440,
            1440,
            header_v0(17_500, 45 * 17_500),
            45 * 175,
            100,
        ),
    ]
    .concat();
    let file = [
        mp4_box(b"ftyp", b"isom"),
        mp4_box(b"mdat", &[0; 4096]),
        mp4_box(b"moov", &moov),
    ]
    .concat();
    let video = probe(&write(&dir, "end.mp4", &file)).unwrap();
    assert_eq!((video.width, video.height), (3440, 1440));
    assert_eq!(video.duration, Duration::from_secs(45));
    assert!((video.fps - 175.0).abs() < 0.01);
}

#[test]
fn reads_64_bit_headers_and_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let moov = [
        mp4_box(b"mvhd", &header_v1(1000, 10_000)),
        video_trak(b"hvc1", 1920, 1080, header_v1(60_000, 600_000), 600, 1000),
    ]
    .concat();
    let mut large_mdat = 1u32.to_be_bytes().to_vec();
    large_mdat.extend_from_slice(b"mdat");
    large_mdat.extend_from_slice(&(16u64 + 32).to_be_bytes());
    large_mdat.extend_from_slice(&[0; 32]);
    let file = [
        mp4_box(b"ftyp", b"isom"),
        large_mdat,
        mp4_box(b"moov", &moov),
    ]
    .concat();
    let video = probe(&write(&dir, "large.mp4", &file)).unwrap();
    assert_eq!(video.codec, Codec::Hevc);
    assert_eq!(video.duration, Duration::from_secs(10));
    assert!((video.fps - 60.0).abs() < 0.01);
}

#[test]
fn uses_the_track_duration_when_the_movie_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let moov = [
        mp4_box(b"mvhd", &header_v0(1000, 0)),
        video_trak(b"avc1", 1280, 720, header_v0(30, 90), 90, 1),
    ]
    .concat();
    let video = probe(&write(&dir, "zero.mp4", &mp4_box(b"moov", &moov))).unwrap();
    assert_eq!(video.codec, Codec::H264);
    assert_eq!(video.duration, Duration::from_secs(3));
}

#[test]
fn a_clip_with_frames_only_on_changes_reports_its_average_rate() {
    let dir = tempfile::tempdir().unwrap();
    let mut trak = video_trak(b"av01", 3440, 1440, header_v0(90_000, 90_000), 1, 1);
    let at = trak.windows(4).position(|w| w == b"stts").unwrap() + 4;
    let gaps: [(u32, u32); 3] = [(20, 1543), (30, 1029), (10, 3086)];
    let mut stts = full_box(0, &3u32.to_be_bytes());
    for (count, gap) in gaps {
        stts.extend_from_slice(&count.to_be_bytes());
        stts.extend_from_slice(&gap.to_be_bytes());
    }
    trak.truncate(at);
    trak.extend_from_slice(&stts);
    let trak = resize_parents(trak, &[b"trak", b"mdia", b"minf", b"stbl", b"stts"]);
    let video = probe(&write(&dir, "vfr.mp4", &mp4_box(b"moov", &trak))).unwrap();
    let expected = 60.0 * 90_000.0 / (20.0 * 1543.0 + 30.0 * 1029.0 + 10.0 * 3086.0);
    assert!(
        (f64::from(video.fps) - expected).abs() < 0.01,
        "{}",
        video.fps
    );
}

fn resize_parents(mut data: Vec<u8>, path: &[&[u8; 4]]) -> Vec<u8> {
    let mut at = 0;
    for kind in path {
        at += data[at..].windows(4).position(|w| w == *kind).unwrap();
        let start = at - 4;
        let size = u32::try_from(data.len() - start).unwrap();
        data[start..start + 4].copy_from_slice(&size.to_be_bytes());
        at += 4;
    }
    data
}

#[test]
fn unknown_codecs_keep_their_code() {
    let dir = tempfile::tempdir().unwrap();
    let moov = video_trak(b"vp09", 640, 360, header_v0(1000, 1000), 30, 33);
    let video = probe(&write(&dir, "vp9.mp4", &mp4_box(b"moov", &moov))).unwrap();
    assert_eq!(video.codec, Codec::Other("vp09".to_owned()));
}

#[test]
fn broken_files_are_errors_not_panics() {
    let dir = tempfile::tempdir().unwrap();
    let real = fs::read(fixture("av1-60fps.mp4")).unwrap();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty.mp4", Vec::new()),
        ("text.mp4", b"this is not a video at all".to_vec()),
        ("cut-header.mp4", real[..40].to_vec()),
        ("cut-moov.mp4", real[..600].to_vec()),
        ("audio-only.mp4", mp4_box(b"moov", &sound_trak())),
        (
            "zero-size-box.mp4",
            [0, 0, 0, 0, b'f', b'r', b'e', b'e'].to_vec(),
        ),
        (
            "huge-size.mp4",
            [0xff, 0xff, 0xff, 0xff, b'm', b'o', b'o', b'v'].to_vec(),
        ),
        (
            "box-too-small.mp4",
            [0, 0, 0, 4, b'f', b't', b'y', b'p'].to_vec(),
        ),
    ];
    for (name, data) in cases {
        assert!(probe(&write(&dir, name, &data)).is_err(), "{name}");
    }
    let huge_duration = [
        mp4_box(b"mvhd", &header_v1(1, u64::MAX)),
        video_trak(b"av01", 64, 64, header_v1(1, u64::MAX), u32::MAX, u32::MAX),
    ]
    .concat();
    assert!(
        probe(&write(
            &dir,
            "huge-duration.mp4",
            &mp4_box(b"moov", &huge_duration)
        ))
        .is_err()
    );
    let mut overflow = mp4_box(b"ftyp", b"isom");
    overflow.extend_from_slice(&1u32.to_be_bytes());
    overflow.extend_from_slice(b"free");
    overflow.extend_from_slice(&u64::MAX.to_be_bytes());
    assert!(probe(&write(&dir, "overflow.mp4", &overflow)).is_err());
    let mut garbage = real.clone();
    for byte in garbage.iter_mut().skip(40).step_by(7) {
        *byte ^= 0x5a;
    }
    let _ = probe(&write(&dir, "garbage.mp4", &garbage));
}

#[test]
fn a_missing_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(probe(&dir.path().join("gone.mp4")).is_err());
}
