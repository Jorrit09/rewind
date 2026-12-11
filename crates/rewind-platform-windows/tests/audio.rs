#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rewind_core::audio::{AudioFormat, AudioStamper};
use rewind_core::platform::{
    AudioDevice, AudioEvent, AudioSource, AudioSourceKind, Capture, CaptureEvent, CaptureOptions,
    CaptureTarget,
};
use rewind_core::time::Timestamp;
use rewind_platform_windows::{AudioError, GpuFrame, WasapiAudio, WgcCapture};

#[derive(Debug)]
enum Owned {
    Chunk {
        samples: Vec<f32>,
        timestamp: Timestamp,
        discontinuity: bool,
    },
    Other(String),
}

fn start(audio: &mut WasapiAudio, kind: AudioSourceKind, device: &AudioDevice) -> Receiver<Owned> {
    let (sender, receiver) = channel();
    audio
        .start(
            kind,
            device,
            Box::new(move |event: AudioEvent<'_>| {
                let owned = match event {
                    AudioEvent::Chunk(chunk) => {
                        assert_eq!(chunk.channels, 2);
                        assert_eq!(chunk.sample_rate, 48_000);
                        Owned::Chunk {
                            samples: chunk.samples.to_vec(),
                            timestamp: chunk.timestamp,
                            discontinuity: chunk.discontinuity,
                        }
                    }
                    other => Owned::Other(format!("{other:?}")),
                };
                let _ = sender.send(owned);
            }),
        )
        .unwrap();
    receiver
}

fn collect(receiver: &Receiver<Owned>, time: Duration) -> Vec<Owned> {
    let end = Instant::now() + time;
    let mut events = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(left) {
            Ok(event) => events.push(event),
            Err(_) => break,
        }
    }
    events
}

fn record(kind: AudioSourceKind, seconds: u64) -> (Vec<Owned>, Timestamp) {
    let mut capture = WgcCapture::default();
    let (frames, frame_receiver) = channel();
    capture
        .start(
            &CaptureTarget::Primary,
            CaptureOptions::default(),
            Box::new(move |event: CaptureEvent<GpuFrame>| {
                if let CaptureEvent::Frame { timestamp, .. } = event {
                    let _ = frames.send(timestamp);
                }
            }),
        )
        .unwrap();
    let mut audio = WasapiAudio::default();
    let receiver = start(&mut audio, kind, &AudioDevice::Default);
    let events = collect(&receiver, Duration::from_secs(seconds));
    audio.stop();
    capture.stop();
    let frame = frame_receiver.try_iter().last().expect("no video frame");
    (events, frame)
}

fn check_stream(events: &[Owned], frame: Timestamp, seconds: u64) {
    let mut stamper = AudioStamper::new(AudioFormat::STANDARD);
    let mut packets = Vec::new();
    let mut loudest = 0.0f32;
    for (index, event) in events.iter().enumerate() {
        let (samples, timestamp, discontinuity) = match event {
            Owned::Chunk {
                samples,
                timestamp,
                discontinuity,
            } => (samples, timestamp, discontinuity),
            Owned::Other(name) => panic!("unexpected event {name}"),
        };
        if index == 0 {
            assert!(discontinuity, "the first chunk starts a new stream");
        }
        loudest = samples.iter().fold(loudest, |max, s| max.max(s.abs()));
        let chunk = rewind_core::platform::AudioChunk {
            samples,
            channels: 2,
            sample_rate: 48_000,
            timestamp: *timestamp,
            discontinuity: *discontinuity,
        };
        packets.extend(stamper.stamp(&chunk).unwrap());
    }
    assert!(!packets.is_empty(), "no audio arrived");
    assert!(packets.windows(2).all(|p| p[0].end() <= p[1].pts));
    let first = packets[0].pts;
    let last = packets[packets.len() - 1].end();
    let covered: Duration = packets.iter().map(|p| p.duration).sum();
    let span = last.duration_since(first);
    let clocks_apart = if frame > last {
        frame.duration_since(last)
    } else {
        last.duration_since(frame)
    };
    println!(
        "{} packets, {:?} of audio over {:?}, loudest {loudest:.3}, {:?} from video",
        packets.len(),
        covered,
        span,
        clocks_apart
    );
    assert!(span >= Duration::from_secs(seconds) - Duration::from_millis(500));
    assert!(loudest > 0.001, "only silence: is something playing?");
    assert!(
        clocks_apart < Duration::from_secs(5),
        "audio and video clocks differ"
    );
}

#[test]
#[ignore = "needs speakers or a headset and something playing"]
fn captures_system_audio_on_the_video_clock() {
    let (events, frame) = record(AudioSourceKind::SystemOutput, 3);
    check_stream(&events, frame, 3);
}

#[test]
#[ignore = "needs a microphone and someone talking"]
fn captures_the_microphone_on_the_video_clock() {
    let (events, frame) = record(AudioSourceKind::Microphone, 3);
    check_stream(&events, frame, 3);
}

#[test]
#[ignore = "needs audio devices"]
fn lists_devices_with_one_default() {
    let audio = WasapiAudio::default();
    for kind in [AudioSourceKind::SystemOutput, AudioSourceKind::Microphone] {
        let devices = audio.devices(kind).unwrap();
        for device in &devices {
            let default = if device.is_default { " (default)" } else { "" };
            println!("{kind:?}: {}{default}", device.name);
            assert!(!device.id.is_empty() && !device.name.is_empty());
        }
        if !devices.is_empty() {
            assert_eq!(devices.iter().filter(|d| d.is_default).count(), 1);
        }
    }
}

#[test]
#[ignore = "needs audio devices"]
fn chosen_devices_are_checked() {
    let mut audio = WasapiAudio::default();
    let unknown = AudioDevice::Id("{0.0.0.00000000}.{not-a-device}".to_owned());
    let result = audio.start(
        AudioSourceKind::SystemOutput,
        &unknown,
        Box::new(|_: AudioEvent<'_>| {}),
    );
    assert!(
        matches!(result, Err(AudioError::DeviceNotFound(_))),
        "{result:?}"
    );

    let microphones = audio.devices(AudioSourceKind::Microphone).unwrap();
    if let Some(microphone) = microphones.first() {
        let wrong_kind = AudioDevice::Id(microphone.id.clone());
        let result = audio.start(
            AudioSourceKind::SystemOutput,
            &wrong_kind,
            Box::new(|_: AudioEvent<'_>| {}),
        );
        assert!(
            matches!(result, Err(AudioError::DeviceNotFound(_))),
            "{result:?}"
        );
    }

    let speakers = audio.devices(AudioSourceKind::SystemOutput).unwrap();
    let speaker = AudioDevice::Id(speakers.first().unwrap().id.clone());
    audio
        .start(
            AudioSourceKind::SystemOutput,
            &speaker,
            Box::new(|_: AudioEvent<'_>| {}),
        )
        .unwrap();
    let again = audio.start(
        AudioSourceKind::SystemOutput,
        &speaker,
        Box::new(|_: AudioEvent<'_>| {}),
    );
    assert!(
        matches!(again, Err(AudioError::AlreadyRunning)),
        "{again:?}"
    );
    audio.stop();
    audio
        .start(
            AudioSourceKind::SystemOutput,
            &speaker,
            Box::new(|_: AudioEvent<'_>| {}),
        )
        .unwrap();
}

#[test]
#[ignore = "needs audio devices"]
fn quick_start_stop_cycles() {
    let mut audio = WasapiAudio::default();
    let started = Instant::now();
    for _ in 0..30 {
        audio
            .start(
                AudioSourceKind::SystemOutput,
                &AudioDevice::Default,
                Box::new(|_: AudioEvent<'_>| {}),
            )
            .unwrap();
        audio.stop();
    }
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
#[ignore = "needs two outputs and someone switching the default output while it runs"]
fn follows_a_switch_of_the_default_output() {
    let mut audio = WasapiAudio::default();
    let default_output = |audio: &WasapiAudio| {
        audio
            .devices(AudioSourceKind::SystemOutput)
            .unwrap()
            .into_iter()
            .find(|d| d.is_default)
            .map(|d| d.name)
    };
    let before = default_output(&audio);
    let receiver = start(
        &mut audio,
        AudioSourceKind::SystemOutput,
        &AudioDevice::Default,
    );
    println!("default output is {before:?}: switch it within 20 seconds");
    let end = Instant::now() + Duration::from_secs(20);
    let mut switched = false;
    let mut chunks_after = 0;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(left) {
            Ok(Owned::Other(name)) => {
                println!("{name}");
                switched |= name == "DefaultDeviceChanged";
            }
            Ok(Owned::Chunk { .. }) if switched => chunks_after += 1,
            Ok(Owned::Chunk { .. }) => {}
            Err(_) => break,
        }
        if chunks_after >= 100 {
            break;
        }
    }
    audio.stop();
    let after = default_output(&audio);
    println!("default output is now {after:?}");
    assert_ne!(before, after, "the default output did not change");
    assert!(switched, "no switch seen");
    assert!(
        chunks_after >= 100,
        "audio did not resume: {chunks_after} chunks"
    );
}

#[test]
#[ignore = "needs two outputs, with sound playing on the default one only"]
fn a_silent_output_sends_little_or_nothing() {
    let mut audio = WasapiAudio::default();
    let silent = audio
        .devices(AudioSourceKind::SystemOutput)
        .unwrap()
        .into_iter()
        .find(|d| !d.is_default)
        .expect("no second output");
    let receiver = start(
        &mut audio,
        AudioSourceKind::SystemOutput,
        &AudioDevice::Id(silent.id),
    );
    let events = collect(&receiver, Duration::from_secs(3));
    audio.stop();
    let chunks = events
        .iter()
        .filter(|e| matches!(e, Owned::Chunk { .. }))
        .count();
    let loud = events.iter().any(|e| match e {
        Owned::Chunk { samples, .. } => samples.iter().any(|s| s.abs() > 0.0001),
        Owned::Other(_) => false,
    });
    println!("{chunks} chunks from {} in 3 s", silent.name);
    assert!(!loud, "the second output is not silent");
}
