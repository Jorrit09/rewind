#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};

use rewind_media::{ShrinkError, ShrinkSettings, is_shrunk, verify};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::ffi;
use tempfile::TempDir;

const TRACKS: [&str; 3] = ["Game and microphone", "Game", "Microphone"];

/// The NVIDIA driver can crash when one process opens several encoders at once.
fn shrink(
    input: &Path,
    output: &Path,
    settings: ShrinkSettings,
    stop: &AtomicBool,
) -> Result<(), ShrinkError> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    rewind_media::shrink(input, output, settings, stop)
}

fn make_clip(dir: &Path, name: &str, video: &[&str], tracks: usize) -> PathBuf {
    make_clip_of(dir, name, video, tracks, 2)
}

fn make_clip_of(dir: &Path, name: &str, video: &[&str], tracks: usize, seconds: u32) -> PathBuf {
    let path = dir.join(name);
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    command.args([
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size=320x180:rate=30:duration={seconds}"),
    ]);
    for track in 0..tracks {
        let frequency = 300 + track * 200;
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={frequency}:sample_rate=48000:duration={seconds}"),
        ]);
    }
    command.args(["-map", "0:v"]);
    for (track, name) in TRACKS.iter().enumerate().take(tracks) {
        command.args(["-map", &format!("{}:a", track + 1)]);
        command.args([
            &format!("-metadata:s:a:{track}"),
            &format!("handler_name={name}"),
        ]);
    }
    command.args(video);
    command.args(["-c:a", "aac", "-ac", "2", "-shortest"]);
    command.arg(&path);
    let status = command
        .status()
        .expect("ffmpeg is on PATH through the test runner");
    assert!(status.success());
    path
}

fn hevc_ten_bit(dir: &Path, name: &str, tracks: usize) -> PathBuf {
    make_clip(
        dir,
        name,
        &[
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv420p10le",
            "-x265-params",
            "log-level=error",
        ],
        tracks,
    )
}

fn streams(path: &Path) -> Vec<(ffi::AVMediaType, ffi::AVCodecID, Option<String>)> {
    let input =
        AVFormatContextInput::open(&std::ffi::CString::new(path.to_str().unwrap()).unwrap())
            .unwrap();
    input
        .streams()
        .iter()
        .map(|s| {
            let title = s.metadata().and_then(|m| {
                m.get(c"handler_name", None, 0)
                    .map(|e| e.value().to_string_lossy().into_owned())
            });
            (s.codecpar().codec_type, s.codecpar().codec_id, title)
        })
        .collect()
}

#[test]
fn shrinks_to_av1_and_opus_and_keeps_every_track() {
    let dir = TempDir::new().unwrap();
    let original = hevc_ten_bit(dir.path(), "clip.mp4", 3);
    let shrunk = rewind_core::unfinished::shrinking_path(&original);

    shrink(
        &original,
        &shrunk,
        ShrinkSettings::STANDARD,
        &AtomicBool::new(false),
    )
    .unwrap();
    verify(&original, &shrunk).unwrap();
    assert!(!is_shrunk(&original).unwrap());
    assert!(is_shrunk(&shrunk).unwrap());

    let streams = streams(&shrunk);
    assert_eq!(streams.len(), 4);
    assert_eq!(streams[0].0, ffi::AVMEDIA_TYPE_VIDEO);
    assert_eq!(streams[0].1, ffi::AV_CODEC_ID_AV1);
    for (track, title) in streams[1..].iter().zip(TRACKS) {
        assert_eq!(track.1, ffi::AV_CODEC_ID_OPUS);
        assert_eq!(track.2.as_deref(), Some(title));
    }
}

#[test]
fn converts_eight_bit_video() {
    let dir = TempDir::new().unwrap();
    let original = make_clip(
        dir.path(),
        "clip.mp4",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p"],
        1,
    );
    let shrunk = dir.path().join("clip.shrunk.mp4");
    shrink(
        &original,
        &shrunk,
        ShrinkSettings::STANDARD,
        &AtomicBool::new(false),
    )
    .unwrap();
    verify(&original, &shrunk).unwrap();
}

#[test]
fn stopping_leaves_no_file() {
    let dir = TempDir::new().unwrap();
    let original = hevc_ten_bit(dir.path(), "clip.mp4", 1);
    let shrunk = dir.path().join("clip.shrunk.mp4");
    let result = shrink(
        &original,
        &shrunk,
        ShrinkSettings::STANDARD,
        &AtomicBool::new(true),
    );
    assert!(matches!(result, Err(ShrinkError::Stopped)));
    assert!(!shrunk.exists());
}

#[test]
fn a_clip_that_is_not_a_video_fails_cleanly() {
    let dir = TempDir::new().unwrap();
    let original = dir.path().join("broken.mp4");
    std::fs::write(&original, b"not a video").unwrap();
    let shrunk = dir.path().join("broken.shrunk.mp4");
    assert!(
        shrink(
            &original,
            &shrunk,
            ShrinkSettings::STANDARD,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(!shrunk.exists());
}

#[test]
fn verify_rejects_missing_tracks_and_wrong_codecs() {
    let dir = TempDir::new().unwrap();
    let original = hevc_ten_bit(dir.path(), "clip.mp4", 3);
    let fewer = dir.path().join("fewer.mp4");
    let one_track = hevc_ten_bit(dir.path(), "one.mp4", 1);
    shrink(
        &one_track,
        &fewer,
        ShrinkSettings::STANDARD,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(matches!(
        verify(&original, &fewer),
        Err(ShrinkError::Mismatch(_))
    ));
    assert!(matches!(
        verify(&original, &original),
        Err(ShrinkError::Mismatch(_))
    ));
}

#[test]
fn verify_rejects_a_shorter_clip() {
    let dir = TempDir::new().unwrap();
    let original = hevc_ten_bit(dir.path(), "clip.mp4", 1);
    let shrunk = dir.path().join("clip.shrunk.mp4");
    shrink(
        &original,
        &shrunk,
        ShrinkSettings::STANDARD,
        &AtomicBool::new(false),
    )
    .unwrap();
    let longer = make_clip_of(
        dir.path(),
        "longer.mp4",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p"],
        1,
        4,
    );
    assert!(matches!(
        verify(&longer, &shrunk),
        Err(ShrinkError::Mismatch(_))
    ));
}

fn video_frames(path: &Path) -> usize {
    let mut input =
        AVFormatContextInput::open(&std::ffi::CString::new(path.to_str().unwrap()).unwrap())
            .unwrap();
    let mut count = 0;
    while let Some(packet) = input.read_packet().unwrap() {
        if packet.stream_index == 0 {
            count += 1;
        }
    }
    count
}

#[test]
fn a_frame_limit_keeps_the_length_with_fewer_frames() {
    let dir = TempDir::new().unwrap();
    let original = hevc_ten_bit(dir.path(), "clip.mp4", 1);
    let shrunk = dir.path().join("shrunk.mp4");

    let settings = ShrinkSettings {
        max_fps: Some(10),
        ..ShrinkSettings::STANDARD
    };
    shrink(&original, &shrunk, settings, &AtomicBool::new(false)).unwrap();
    verify(&original, &shrunk).unwrap();

    let expected = video_frames(&original) / 3;
    let frames = video_frames(&shrunk);
    assert!(
        frames.abs_diff(expected) <= 1,
        "{frames} frames, expected {expected}"
    );
}
