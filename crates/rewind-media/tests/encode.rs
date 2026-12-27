#![cfg(windows)]
#![allow(clippy::unwrap_used)]

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use rewind_core::buffer::VideoPacket;
use rewind_core::platform::{Capture, CaptureEvent, CaptureOptions, CaptureTarget};
use rewind_core::time::Timestamp;
use rewind_media::{EncoderSettings, VideoCodec, open_encoder};
use rewind_platform_windows::{GpuFrame, WgcCapture, encoder_gpu};

fn start_capture(capture: &mut WgcCapture) -> Receiver<(GpuFrame, Timestamp)> {
    let (sender, receiver) = mpsc::channel();
    capture
        .start(
            &CaptureTarget::Primary,
            CaptureOptions {
                max_fps: Some(60),
                cursor: true,
            },
            Box::new(move |event: CaptureEvent<GpuFrame>| {
                if let CaptureEvent::Frame { frame, timestamp } = event {
                    let _ = sender.send((frame, timestamp));
                }
            }),
        )
        .unwrap();
    receiver
}

#[test]
#[ignore = "needs an NVIDIA or AMD GPU"]
fn the_encoder_opens_on_a_blank_frame() {
    let gpu = encoder_gpu().expect("no NVIDIA or AMD GPU");
    let frame = GpuFrame::blank(1920, 1080).unwrap();
    open_encoder(gpu.vendor, &frame, EncoderSettings::default()).unwrap();
}

#[test]
#[ignore = "needs an NVIDIA or AMD GPU and a desktop session"]
fn encodes_captured_frames_on_the_gpu() {
    let gpu = encoder_gpu().expect("no NVIDIA or AMD GPU");
    let mut capture = WgcCapture::default();
    let receiver = start_capture(&mut capture);
    let (frame, first) = receiver.recv_timeout(Duration::from_secs(2)).unwrap();

    let settings = EncoderSettings::default();
    let mut encoder = open_encoder(gpu.vendor, &frame, settings).unwrap();
    let format = encoder.format().clone();
    assert!(matches!(format.codec, VideoCodec::Av1 | VideoCodec::Hevc));
    assert!(!format.extradata.is_empty());

    let mut packets: Vec<VideoPacket> = Vec::new();
    encoder
        .encode(Box::new(frame), first, &mut packets)
        .unwrap();
    let mut frames = 1;
    let mut last = first;
    let end = Instant::now() + Duration::from_secs(3);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let Ok((frame, time)) = receiver.recv_timeout(left) else {
            break;
        };
        encoder.encode(Box::new(frame), time, &mut packets).unwrap();
        frames += 1;
        last = time;
    }
    capture.stop();
    encoder.finish(&mut packets).unwrap();

    assert!(frames > 30, "only {frames} frames");
    assert_eq!(packets.len(), frames);
    assert!(packets[0].keyframe);
    assert_eq!(packets[0].pts, first);
    assert!(packets.windows(2).all(|pair| pair[0].dts < pair[1].dts));
    assert!(packets.iter().all(|packet| !packet.data.is_empty()));

    let keyframes: Vec<_> = packets
        .iter()
        .filter(|p| p.keyframe)
        .map(|p| p.pts)
        .collect();
    let span = last.duration_since(first);
    let expected = span.as_secs_f64() / settings.keyframe_interval.as_secs_f64();
    assert!(keyframes.len() as f64 >= expected.floor(), "{keyframes:?}");
    assert!(
        keyframes
            .windows(2)
            .all(|pair| pair[1].duration_since(pair[0]) >= settings.keyframe_interval),
        "{keyframes:?}"
    );
    println!(
        "{} {}x{}: {} frames, {} keyframes, {} KiB",
        format.encoder,
        format.width,
        format.height,
        packets.len(),
        keyframes.len(),
        packets.iter().map(|p| p.data.len()).sum::<usize>() / 1024
    );
}
