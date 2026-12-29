#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use rewind_core::audio::AudioFormat;
use rewind_core::banner::SaveFailure;
use rewind_core::buffer::{AudioPacket, Clip, VideoPacket};
use rewind_core::time::Timestamp;
use rewind_media::{SaveRequest, VideoCodec, VideoFormat, save_now, write_mp4};
use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use tempfile::TempDir;

const FPS: u64 = 30;
const SECONDS: u64 = 6;
const BASE: u64 = 1_000_000_000;
const TICKS_PER_SECOND: u64 = 10_000_000;

fn c_path(path: &Path) -> CString {
    CString::new(path.to_str().unwrap()).unwrap()
}

fn source_clip(dir: &Path) -> (Arc<VideoFormat>, Vec<VideoPacket>) {
    let path = dir.join("source.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(format!(
            "testsrc2=size=320x180:rate={FPS}:duration={SECONDS}"
        ))
        .args(["-c:v", "libx265", "-x265-params"])
        .arg(format!(
            "log-level=error:keyint={}:min-keyint={}:bframes=0:scenecut=0",
            2 * FPS,
            2 * FPS
        ))
        .arg(&path)
        .status()
        .expect("ffmpeg is on PATH through the test runner");
    assert!(status.success());

    let mut input = AVFormatContextInput::open(&c_path(&path)).unwrap();
    let (base, format) = {
        let stream = &input.streams()[0];
        let base = stream.time_base;
        let codecpar = stream.codecpar();
        let extradata = unsafe {
            std::slice::from_raw_parts(
                codecpar.extradata,
                usize::try_from(codecpar.extradata_size).unwrap(),
            )
        };
        let format = Arc::new(VideoFormat {
            codec: VideoCodec::Hevc,
            encoder: "test",
            width: 320,
            height: 180,
            ten_bit: false,
            extradata: Arc::from(extradata),
        });
        (base, format)
    };
    let ticks = |value: i64| {
        let ticks = value * i64::from(base.num) * TICKS_PER_SECOND as i64 / i64::from(base.den);
        Timestamp::from_ticks(BASE.checked_add_signed(ticks).unwrap())
    };
    let mut packets = Vec::new();
    while let Some(packet) = input.read_packet().unwrap() {
        let data = unsafe {
            std::slice::from_raw_parts(packet.data, usize::try_from(packet.size).unwrap())
        };
        packets.push(VideoPacket {
            pts: ticks(packet.pts),
            dts: ticks(packet.dts),
            duration: Duration::from_nanos(1_000_000_000 / FPS),
            keyframe: packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0,
            data: Arc::from(data),
        });
    }
    (format, packets)
}

fn audio_until(end: Timestamp) -> Vec<AudioPacket> {
    let chunk = Duration::from_millis(10);
    let samples = 480 * usize::from(AudioFormat::STANDARD.channels);
    let mut at = Timestamp::from_ticks(BASE);
    let mut packets = Vec::new();
    while at < end {
        packets.push(AudioPacket::audio(
            at,
            chunk,
            Arc::from(vec![0.1_f32; samples]),
        ));
        at = at.saturating_add(chunk);
    }
    packets
}

fn first_frame_and_count(path: &Path) -> (f64, usize, f64) {
    let mut input = AVFormatContextInput::open(&c_path(path)).unwrap();
    let duration = input.duration as f64 / 1_000_000.0;
    let (base, mut decoder) = {
        let stream = &input.streams()[0];
        let codecpar = stream.codecpar();
        let codec = AVCodec::find_decoder(codecpar.codec_id).unwrap();
        let mut decoder = AVCodecContext::new(&codec);
        decoder.apply_codecpar(&codecpar).unwrap();
        decoder.set_pkt_timebase(stream.time_base);
        decoder.open(None).unwrap();
        (stream.time_base, decoder)
    };
    let mut frames = Vec::new();
    let mut collect = |decoder: &mut AVCodecContext| loop {
        match decoder.receive_frame() {
            Ok(frame) => frames.push(frame.best_effort_timestamp),
            Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => break,
            Err(error) => panic!("{error}"),
        }
    };
    while let Some(packet) = input.read_packet().unwrap() {
        if packet.stream_index == 0 {
            decoder.send_packet(Some(&packet)).unwrap();
            collect(&mut decoder);
        }
    }
    decoder.send_packet(None).unwrap();
    collect(&mut decoder);
    let first =
        frames.iter().min().copied().unwrap() as f64 * f64::from(base.num) / f64::from(base.den);
    (first, frames.len(), duration)
}

#[test]
fn a_clip_is_exactly_as_long_as_the_window() {
    let dir = TempDir::new().unwrap();
    let (format, video) = source_clip(dir.path());
    let window = Duration::from_millis(3_500);
    let end = video.iter().map(VideoPacket::end).max().unwrap();
    let keyframe_before = end.saturating_sub(window);
    let first = video
        .iter()
        .rposition(|p| p.keyframe && p.pts <= keyframe_before)
        .unwrap();
    let clip = Clip {
        config: format,
        video: video[first..].to_vec(),
        audio: vec![audio_until(end)],
        window,
    };
    assert!(clip.first_frame() < clip.start());
    assert_eq!(clip.duration(), window);

    let path = dir.path().join("clip.mp4");
    write_mp4(&path, &clip, AudioFormat::STANDARD).unwrap();

    let (first_shown, frames, duration) = first_frame_and_count(&path);
    assert!((duration - 3.5).abs() < 0.05, "duration {duration}");
    assert!(first_shown.abs() < 0.02, "first frame at {first_shown}");
    let expected = 3.5 * FPS as f64;
    assert!((frames as f64 - expected).abs() <= 1.0, "{frames} frames");
}

#[test]
fn a_clip_shorter_than_the_window_starts_at_its_first_frame() {
    let dir = TempDir::new().unwrap();
    let (format, video) = source_clip(dir.path());
    let clip = Clip {
        config: format,
        video,
        audio: Vec::new(),
        window: Duration::from_secs(45),
    };
    assert_eq!(clip.start(), clip.first_frame());
    let missing = Duration::from_secs(SECONDS).abs_diff(clip.duration());
    assert!(missing < Duration::from_millis(1), "{missing:?}");
}

fn save_request(clips: &Path, rescue_dirs: Vec<PathBuf>, source: &Path) -> SaveRequest {
    let (config, video) = source_clip(source);
    SaveRequest {
        clip: Clip {
            config,
            video,
            audio: Vec::new(),
            window: Duration::from_secs(45),
        },
        audio_format: AudioFormat::STANDARD,
        dir: clips.join("Game"),
        rescue_dirs,
        stem: "clip".to_owned(),
    }
}

#[test]
fn a_clip_goes_to_the_first_rescue_folder_that_works() {
    let dir = TempDir::new().unwrap();
    // A file in the place of a folder is as unusable as a drive that is gone.
    let (clips, blocked) = (dir.path().join("clips"), dir.path().join("blocked"));
    std::fs::write(&clips, b"").unwrap();
    std::fs::write(&blocked, b"").unwrap();
    let rescue = dir.path().join("rescue");
    let request = save_request(&clips, vec![blocked, rescue.clone()], dir.path());
    let saved = save_now(&request).unwrap();
    assert_eq!(saved.path, rescue.join("clip.mp4"));
    assert_eq!(saved.rescued, Some(SaveFailure::Other));
    assert!(first_frame_and_count(&saved.path).1 > 0);
}

#[test]
fn a_folder_that_comes_back_quickly_still_gets_the_clip() {
    let dir = TempDir::new().unwrap();
    let clips = dir.path().join("clips");
    std::fs::write(&clips, b"").unwrap();
    let request = save_request(&clips, vec![dir.path().join("rescue")], dir.path());
    let blocked = clips.clone();
    let back = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(blocked).unwrap();
    });
    let saved = save_now(&request).unwrap();
    back.join().unwrap();
    assert_eq!(saved.path, clips.join("Game").join("clip.mp4"));
    assert_eq!(saved.rescued, None);
}
