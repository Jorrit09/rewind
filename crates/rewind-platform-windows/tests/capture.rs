#![cfg(windows)]
#![allow(clippy::unwrap_used)]

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rewind_core::platform::{
    Capture, CaptureEvent, CaptureOptions, CaptureSink, CaptureTarget, GpuSurface, MonitorId,
};
use rewind_core::time::Timestamp;
use rewind_platform_windows::{CaptureError, GpuFrame, WgcCapture};

struct ChannelSink(Sender<CaptureEvent<GpuFrame>>);

impl CaptureSink<GpuFrame> for ChannelSink {
    fn on_event(&mut self, event: CaptureEvent<GpuFrame>) {
        let _ = self.0.send(event);
    }
}

fn start(capture: &mut WgcCapture, options: CaptureOptions) -> Receiver<CaptureEvent<GpuFrame>> {
    let (sender, receiver) = channel();
    capture
        .start(
            &CaptureTarget::Primary,
            options,
            Box::new(ChannelSink(sender)),
        )
        .unwrap();
    receiver
}

fn frames_for(
    receiver: &Receiver<CaptureEvent<GpuFrame>>,
    time: Duration,
) -> Vec<(u32, u32, Timestamp)> {
    let end = Instant::now() + time;
    let mut frames = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(left) {
            Ok(CaptureEvent::Frame { frame, timestamp }) => {
                frames.push((frame.width(), frame.height(), timestamp));
            }
            Ok(other) => panic!("unexpected event {other:?}"),
            Err(_) => break,
        }
    }
    frames
}

#[test]
#[ignore = "needs an interactive desktop"]
fn lists_monitors_with_one_primary() {
    let monitors = WgcCapture::default().monitors().unwrap();
    eprintln!("{monitors:#?}");
    assert!(!monitors.is_empty());
    assert_eq!(monitors.iter().filter(|m| m.primary).count(), 1);
    assert!(
        monitors
            .iter()
            .all(|m| m.width > 0 && m.height > 0 && !m.id.0.is_empty())
    );
}

#[test]
#[ignore = "needs an interactive desktop"]
fn captures_the_primary_monitor_on_the_gpu() {
    let primary = WgcCapture::default()
        .monitors()
        .unwrap()
        .into_iter()
        .find(|m| m.primary)
        .unwrap();
    let mut capture = WgcCapture::default();
    let receiver = start(&mut capture, CaptureOptions::default());

    let frames = frames_for(&receiver, Duration::from_secs(3));
    capture.stop();
    eprintln!("{} frames in 3 s from {}", frames.len(), primary.name);

    assert!(!frames.is_empty());
    let (width, height, _) = frames[0];
    assert!(frames.iter().all(|&(w, h, _)| (w, h) == (width, height)));
    assert_eq!((width, height), (primary.width, primary.height));
    assert!(frames.windows(2).all(|pair| pair[0].2 < pair[1].2));
}

#[test]
#[ignore = "needs an interactive desktop"]
fn start_stop_and_restart() {
    let mut capture = WgcCapture::default();
    let _receiver = start(&mut capture, CaptureOptions::default());
    let (sender, _) = channel();
    let again = capture.start(
        &CaptureTarget::Primary,
        CaptureOptions::default(),
        Box::new(ChannelSink(sender)),
    );
    assert!(matches!(again, Err(CaptureError::AlreadyRunning)));

    capture.stop();
    capture.stop();
    let receiver = start(
        &mut capture,
        CaptureOptions {
            max_fps: Some(10),
            cursor: false,
        },
    );
    let frames = frames_for(&receiver, Duration::from_secs(2));
    eprintln!("{} frames in 2 s at max 10 fps", frames.len());
    let shortest_gap = frames
        .windows(2)
        .map(|pair| pair[1].2.duration_since(pair[0].2))
        .min()
        .unwrap();
    assert!(
        shortest_gap >= Duration::from_millis(80),
        "{shortest_gap:?}"
    );
}

#[test]
#[ignore = "needs an interactive desktop"]
fn unknown_monitor_is_an_error() {
    let (sender, _) = channel();
    let target = CaptureTarget::Monitor(MonitorId("\\\\.\\DISPLAY99".to_owned()));
    let result = WgcCapture::default().start(
        &target,
        CaptureOptions::default(),
        Box::new(ChannelSink(sender)),
    );
    assert!(matches!(result, Err(CaptureError::MonitorNotFound(_))));
}

#[test]
#[ignore = "needs an interactive desktop"]
fn captures_every_monitor_by_id() {
    let mut capture = WgcCapture::default();
    for monitor in capture.monitors().unwrap() {
        let (sender, receiver) = channel();
        capture
            .start(
                &CaptureTarget::Monitor(monitor.id.clone()),
                CaptureOptions::default(),
                Box::new(ChannelSink(sender)),
            )
            .unwrap();
        let frames = frames_for(&receiver, Duration::from_secs(1));
        capture.stop();
        assert!(!frames.is_empty(), "{}", monitor.name);
        assert_eq!((frames[0].0, frames[0].1), (monitor.width, monitor.height));
    }
}

#[test]
#[ignore = "needs an interactive desktop"]
fn quick_start_stop_cycles_end_cleanly() {
    let mut capture = WgcCapture::default();
    let mut last = None;
    for _ in 0..30 {
        last = Some(start(&mut capture, CaptureOptions::default()));
        std::thread::sleep(Duration::from_millis(20));
        capture.stop();
    }
    let receiver = last.unwrap();
    while let Ok(event) = receiver.try_recv() {
        assert!(matches!(event, CaptureEvent::Frame { .. }), "{event:?}");
    }
    assert!(matches!(
        receiver.recv_timeout(Duration::from_secs(1)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    ));
}
