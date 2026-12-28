use std::fs;
use std::sync::mpsc::{Receiver, channel};

use rewind_platform_windows::VideoDevice;

use super::*;

const PATIENCE: Duration = Duration::from_secs(10);
const AV1: &str = "av1-60fps.mp4";
const HEVC: &str = "hevc-30fps-reserved.mp4";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rewind-library/tests/fixtures")
        .join(name)
}

struct Session {
    player: Player,
    redraws: Receiver<()>,
    _device: VideoDevice,
}

impl Session {
    fn start() -> Self {
        let device = VideoDevice::open().unwrap();
        let (redraw, redraws) = channel();
        let redraw = Box::new(move || {
            let _ = redraw.send(());
        });
        let player = unsafe { Player::start(device.handle(), redraw) }.unwrap();
        Self {
            player,
            redraws,
            _device: device,
        }
    }

    fn open(clip: &Path, play: bool) -> Self {
        let session = Self::start();
        session.player.open(clip, play);
        session
    }

    fn next_frame(&self) -> VideoFrame {
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            if let Some(frame) = self.player.frame() {
                return frame;
            }
            assert!(!self.player.status().failed, "the player gave up");
            let _ = self.redraws.recv_timeout(Duration::from_millis(5));
        }
        panic!("no picture");
    }

    /// Waits until the player rests and returns when the last picture belongs.
    fn settle(&self) -> f64 {
        let mut time = self.next_frame().time;
        while self
            .redraws
            .recv_timeout(Duration::from_millis(300))
            .is_ok()
        {
            if let Some(frame) = self.player.frame() {
                time = frame.time;
            }
        }
        time
    }
}

#[test]
fn shows_the_first_picture_and_knows_the_clip() {
    for clip in [AV1, HEVC] {
        let session = Session::open(&fixture(clip), false);
        let frame = session.next_frame();
        assert!(frame.time.abs() < 0.05, "{clip} starts at {}", frame.time);
        let picture = frame.picture();
        assert!(!picture.texture.is_null() && picture.width > 0);
        let status = session.player.status();
        assert!(status.duration > 0.0 && status.aspect > 1.0);
        assert!(!status.playing && !status.failed);
        assert_eq!(status.position, 0.0);
    }
}

#[test]
fn plays_to_the_end_and_then_from_the_start_again() {
    let session = Session::open(&fixture(AV1), true);
    let mut last = session.next_frame().time;
    let started = Instant::now();
    let mut shown = 1;
    while session.player.status().playing {
        assert!(started.elapsed() < PATIENCE);
        if let Some(frame) = session.player.frame() {
            assert!(frame.time > last);
            last = frame.time;
            shown += 1;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let status = session.player.status();
    assert_eq!(status.position, status.duration);
    assert!((started.elapsed().as_secs_f64() - status.duration).abs() < 0.5);
    assert!(shown > 10, "only {shown} pictures");

    session.player.play();
    assert!(session.next_frame().time < 0.1);
}

#[test]
fn seeks_to_the_exact_picture_and_steps_both_ways() {
    let session = Session::open(&fixture(AV1), false);
    session.next_frame();
    let duration = session.player.status().duration;
    let at = duration / 2.0;
    session.player.scrub(at);
    let scrubbed = session.settle();
    session.player.seek(at);
    let sought = session.settle();
    assert_eq!(scrubbed, sought);
    assert!(sought <= at + SAME_PICTURE && at - sought < 0.1);

    session.player.step_forward();
    let next = session.settle();
    assert!(next > sought && next - sought < 0.1);
    session.player.step_back();
    assert_eq!(session.settle(), sought);
    session.player.step_back();
    let before = session.settle();
    assert!(before < sought && sought - before < 0.1);
    assert_eq!(session.player.status().position, before);
}

#[test]
fn seeking_outside_the_clip_stays_inside() {
    let session = Session::open(&fixture(HEVC), false);
    session.next_frame();
    let status = session.player.status();
    session.player.seek(status.duration + 100.0);
    assert!(session.settle() > status.duration / 2.0);
    assert!(session.player.status().position <= status.duration);
    session.player.seek(-5.0);
    assert!(session.settle() < 0.1);
    session.player.step_back();
    thread::sleep(Duration::from_millis(200));
    assert!(session.player.status().position < 0.1);
}

#[test]
fn a_part_without_pictures_does_not_stop_the_clock() {
    let now = Instant::now();
    let mut state = State {
        duration: 10.0,
        playing: true,
        ..State::default()
    };
    state.seek(Target::At(8.0), now);
    let serial = state.video_serial;
    let shared = Shared {
        state: Mutex::new(state),
        changed: Condvar::new(),
        redraw: Box::new(|| {}),
        output: Mutex::new(None),
    };
    push(&shared, serial - 1, Vec::new(), None);
    assert!(shared.lock().holding, "that was for an older request");
    no_more(&shared, serial);
    push(&shared, serial, Vec::new(), None);
    let mut state = shared.lock();
    assert!(!state.holding && state.clock.running());
    let now = Instant::now();
    assert!(state.next_draw(now).unwrap() > Duration::from_millis(20));
    state.pause(now);
    assert_eq!(state.next_draw(now), None);
}

#[test]
fn the_last_of_many_requests_wins() {
    let session = Session::open(&fixture(HEVC), true);
    for _ in 0..20 {
        session.player.open(&fixture(AV1), true);
        session.player.seek(0.5);
        session.player.open(&fixture(HEVC), false);
    }
    session.next_frame();
    let duration = session.player.status().duration;
    for step in 0..50 {
        session.player.scrub(duration * f64::from(step) / 50.0);
    }
    let at = duration * 0.25;
    session.player.seek(at);
    let shown = session.settle();
    assert!(shown <= at + SAME_PICTURE && at - shown < 0.1);
    session.player.close();
    assert_eq!(session.player.status().duration, 0.0);
}

#[test]
fn a_file_that_is_no_clip_fails_and_the_next_one_still_plays() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken.mp4");
    fs::write(&broken, b"not a video").unwrap();
    let session = Session::start();
    for clip in [broken, dir.path().join("missing.mp4")] {
        session.player.open(&clip, true);
        let started = Instant::now();
        while !session.player.status().failed {
            assert!(started.elapsed() < PATIENCE);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!session.player.status().playing);
    }
    session.player.open(&fixture(AV1), true);
    session.next_frame();
    assert!(!session.player.status().failed);
}

#[test]
fn a_playing_clip_can_be_renamed_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    fs::copy(fixture(HEVC), &clip).unwrap();
    let session = Session::open(&clip, true);
    session.next_frame();
    let renamed = dir.path().join("renamed.mp4");
    fs::rename(&clip, &renamed).unwrap();
    fs::remove_file(&renamed).unwrap();
    session.player.seek(0.0);
    session.next_frame();
}

#[test]
fn decodes_without_the_graphics_card() {
    let device = VideoDevice::open().unwrap();
    let device = crate::encoder::d3d11::device_context(device.handle()).unwrap();
    for clip in [AV1, HEVC] {
        let (mut reader, first) = VideoReader::try_open(&fixture(clip), &device, false).unwrap();
        assert!(!first.picture().texture.is_null());
        let mut last = first.time;
        while let Some(frame) = reader.next().unwrap() {
            assert!(frame.time > last);
            last = frame.time;
        }
        assert!(reader.ended());
    }
}

#[test]
fn sound_keeps_up_with_the_clock() {
    let clip = fixture(AV1);
    let mut reader = AudioReader::open(&clip).unwrap().expect("sound");
    reader.seek(0.5).unwrap();
    let first = reader.next().unwrap().unwrap();
    assert_eq!(first.len() % reader.channels(), 0);

    let session = Session::open(&clip, true);
    session.player.set_speed(2.0);
    session.next_frame();
    let mut feed = session.player.feed();
    let mut block = [0.0; 960];
    let mut plays = 0;
    let started = Instant::now();
    while session.player.status().playing && started.elapsed() < PATIENCE {
        session.player.frame();
        plays += usize::from(feed.fill(&mut block, Duration::from_millis(20)));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(plays > 10);
    assert!(!feed.fill(&mut block, Duration::ZERO));
}

/// Prints how fast a clip opens and seeks: set `REWIND_CLIP` and run with `--ignored --nocapture`.
#[test]
#[ignore = "measures a clip of your own"]
#[allow(clippy::print_stdout)]
fn measure() {
    let clip = PathBuf::from(std::env::var("REWIND_CLIP").unwrap());
    let session = Session::start();
    for round in 0..3 {
        let started = Instant::now();
        session.player.open(&clip, false);
        session.next_frame();
        println!("open {round}: {:?}", started.elapsed());
    }
    let duration = session.player.status().duration;
    for part in [0.1, 0.35, 0.5, 0.75, 0.95] {
        let at = duration * part;
        let started = Instant::now();
        session.player.scrub(at);
        let near = session.next_frame().time;
        let first = started.elapsed();
        while session.redraws.try_recv().is_ok() {}
        let started = Instant::now();
        session.player.seek(at);
        let exact = session.next_frame().time;
        println!(
            "{at:.2}: near {near:.2} in {first:?}, exact {exact:.2} in {:?}",
            started.elapsed()
        );
    }
}
