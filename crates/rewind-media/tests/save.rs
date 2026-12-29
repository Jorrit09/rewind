#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::ffi::CString;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rewind_core::audio::{AudioFormat, AudioStamper};
use rewind_core::buffer::{AudioPacket, ReplayBuffer};
use rewind_core::naming::clip_stem;
use rewind_core::platform::{
    AudioDevice, AudioEvent, AudioSource, AudioSourceKind, Capture, CaptureEvent, CaptureOptions,
    CaptureTarget,
};
use rewind_core::time::Timestamp;
use rewind_media::{EncoderSettings, SaveRequest, open_encoder, save_now};
use rewind_platform_windows::{GpuFrame, WasapiAudio, WgcCapture, encoder_gpu, local_time};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::ffi;

enum Input {
    Frame(GpuFrame, Timestamp),
    Audio(AudioPacket),
}

#[test]
#[ignore = "needs an NVIDIA or AMD GPU, a desktop session and something playing"]
fn saves_the_last_seconds_as_mp4() {
    let window = Duration::from_secs(5);
    let gpu = encoder_gpu().expect("no NVIDIA or AMD GPU");
    let (sender, inputs) = mpsc::channel();

    let mut capture = WgcCapture::default();
    let frames = sender.clone();
    capture
        .start(
            &CaptureTarget::Primary,
            CaptureOptions {
                max_fps: Some(60),
                cursor: true,
            },
            Box::new(move |event: CaptureEvent<GpuFrame>| {
                if let CaptureEvent::Frame { frame, timestamp } = event {
                    let _ = frames.send(Input::Frame(frame, timestamp));
                }
            }),
        )
        .unwrap();
    let mut audio = WasapiAudio::default();
    let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
    audio
        .start(
            AudioSourceKind::SystemOutput,
            &AudioDevice::Default,
            Box::new(move |event: AudioEvent<'_>| {
                if let AudioEvent::Chunk(chunk) = event
                    && let Ok(Some(packet)) = stamper.stamp(&chunk)
                {
                    let _ = sender.send(Input::Audio(packet));
                }
            }),
        )
        .unwrap();

    let mut buffer = ReplayBuffer::new(window, 1);
    let mut encoder = None;
    let mut packets = Vec::new();
    let end = Instant::now() + window + Duration::from_secs(2);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match inputs.recv_timeout(left) {
            Ok(Input::Frame(frame, time)) => {
                let encoder = encoder.get_or_insert_with(|| {
                    let encoder =
                        open_encoder(gpu.vendor, &frame, EncoderSettings::default()).unwrap();
                    buffer.start_segment(encoder.format().clone());
                    encoder
                });
                encoder.encode(Box::new(frame), time, &mut packets).unwrap();
                for packet in packets.drain(..) {
                    buffer.push_video(packet).unwrap();
                }
            }
            Ok(Input::Audio(packet)) => {
                let _ = buffer.push_audio(0, packet);
            }
            Err(_) => break,
        }
    }
    capture.stop();
    audio.stop();

    let clip = buffer.snapshot().expect("nothing recorded");
    let span = clip.duration();
    assert!(
        span >= window - Duration::from_millis(1500),
        "only {span:?}"
    );
    assert!(span <= window + Duration::from_millis(1500), "{span:?}");

    let dir = std::env::temp_dir().join("rewind-test-clips");
    let started = Instant::now();
    let saved = save_now(&SaveRequest {
        rescue_dirs: Vec::new(),
        clip,
        audio_format: AudioFormat::STANDARD,
        dir,
        stem: clip_stem("Rewind test", local_time()),
    })
    .unwrap();
    assert!(saved.rescued.is_none());
    let path = saved.path;
    println!("saved {} in {:?}", path.display(), started.elapsed());

    let input = AVFormatContextInput::open(&CString::new(path.to_str().unwrap()).unwrap()).unwrap();
    let streams = input.streams();
    assert_eq!(streams.len(), 2);
    let video = &streams[0];
    let sound = &streams[1];
    assert_eq!(video.codecpar().codec_type, ffi::AVMEDIA_TYPE_VIDEO);
    assert_eq!(sound.codecpar().codec_type, ffi::AVMEDIA_TYPE_AUDIO);
    assert_eq!(sound.codecpar().codec_id, ffi::AV_CODEC_ID_AAC);
    let seconds = |stream: &rsmpeg::avformat::AVStreamRef<'_>| {
        stream.duration as f64 * f64::from(stream.time_base.num) / f64::from(stream.time_base.den)
    };
    let (video_seconds, audio_seconds) = (seconds(video), seconds(sound));
    println!("video {video_seconds:.3} s, audio {audio_seconds:.3} s, clip {span:?}");
    assert!((video_seconds - span.as_secs_f64()).abs() < 0.2);
    assert!((audio_seconds - video_seconds).abs() < 0.1);
    drop(input);
    let boxes = top_level_boxes(&path);
    assert!(
        boxes.starts_with(&["ftyp".to_owned(), "moov".to_owned()]),
        "{boxes:?}"
    );
    std::fs::remove_file(&path).unwrap();
}

fn top_level_boxes(path: &std::path::Path) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).unwrap();
    let length = file.metadata().unwrap().len();
    let mut names = Vec::new();
    let mut offset = 0;
    while offset + 8 <= length {
        let mut header = [0u8; 8];
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.read_exact(&mut header).unwrap();
        let size = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        names.push(String::from_utf8_lossy(&header[4..]).into_owned());
        if size < 8 {
            break;
        }
        offset += size;
    }
    names
}
