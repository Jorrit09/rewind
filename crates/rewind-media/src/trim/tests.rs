use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tempfile::TempDir;

use super::*;
use crate::shrink::ShrinkSettings;

const FPS: usize = 30;
/// Pictures show their own number as black and white bars, one for every bit.
const BITS: usize = 10;
const NUMBERED: &str = "geq=lum='255*mod(floor(N/pow(2,floor(X/32))),2)':cb=128:cr=128";
const HEVC: &[&str] = &[
    "-c:v",
    "libx265",
    "-pix_fmt",
    "yuv420p10le",
    "-tag:v",
    "hvc1",
    "-x265-params",
    "log-level=error:keyint=30:min-keyint=30:scenecut=0:bframes=0:open-gop=0",
];
/// Keyframes that keep counting from the pictures before them.
const HEVC_OPEN: &[&str] = &[
    "-c:v",
    "libx265",
    "-tag:v",
    "hvc1",
    "-x265-params",
    "log-level=error:keyint=30:min-keyint=30:scenecut=0:open-gop=1",
];
const AV1: &[&str] = &[
    "-c:v",
    "libsvtav1",
    "-pix_fmt",
    "yuv420p10le",
    "-preset",
    "12",
    "-g",
    "30",
];
const H264: &[&str] = &[
    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "30", "-bf", "2",
];
const NAMES: [&str; 2] = ["All sound", "Microphone"];

/// The NVIDIA driver can crash when one process opens several encoders at once.
fn one_encoder() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ffmpeg(args: &[&str]) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-nostdin"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output.stdout
}

struct Clips {
    dir: TempDir,
    clip: PathBuf,
}

impl Clips {
    fn new(video: &[&str], filter: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let picture = format!("color=s=320x180:r={FPS}:d=4,{NUMBERED}{filter}");
        let mut args = vec!["-f", "lavfi", "-i", &picture];
        for _ in NAMES {
            args.extend(["-f", "lavfi", "-i", "sine=f=440:r=48000:d=4"]);
        }
        args.extend(["-map", "0:v", "-map", "1:a", "-map", "2:a"]);
        let names = NAMES.map(|name| format!("handler_name={name}"));
        args.extend(["-metadata:s:a:0", &names[0], "-metadata:s:a:1", &names[1]]);
        args.extend(video);
        args.extend(["-fps_mode", "passthrough", "-c:a", "aac"]);
        args.push(clip.to_str().unwrap());
        ffmpeg(&args);
        Self { dir, clip }
    }

    fn trim(&self, from: f64, to: f64, on_gpu: bool) -> PathBuf {
        let _turn = one_encoder();
        let output = self.dir.path().join("piece.mp4");
        let stop = AtomicBool::new(false);
        trim_on(&self.clip, &output, from, to, &stop, on_gpu).unwrap();
        output
    }
}

/// The numbers of the pictures in a clip.
fn pictures(clip: &Path) -> Vec<usize> {
    let args = ["-i", clip.to_str().unwrap(), "-map", "0:v", "-fps_mode"];
    let rest = ["passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "-"];
    let frames = ffmpeg(&[&args[..], &rest].concat());
    frames
        .chunks(320 * 180)
        .map(|frame| {
            let middle = &frame[320 * 90..];
            (0..BITS)
                .filter(|bit| middle[bit * 32 + 16] > 127)
                .map(|bit| 1 << bit)
                .sum()
        })
        .collect()
}

fn times(clip: &Path) -> Vec<f64> {
    let mut input = source::open(clip).unwrap();
    let base = input.streams()[0].time_base;
    let mut times = Vec::new();
    while let Some(packet) = input.read_packet().unwrap() {
        if packet.stream_index == 0 {
            times.push(source::seconds(packet.pts, base));
        }
    }
    times.sort_by(f64::total_cmp);
    times
}

#[test]
fn a_piece_has_exactly_the_chosen_pictures() {
    for (name, video) in [("HEVC", HEVC), ("AV1", AV1)] {
        let clips = Clips::new(video, "");
        for on_gpu in [true, false] {
            for (from, to, expected) in [
                (1.21, 2.9, 36..87),
                (1.0, 2.0, 30..60),
                (0.0, 0.5, 0..15),
                (1.35, 1.45, 40..44),
                (3.51, 4.0, 105..120),
                (3.51, 99.0, 105..120),
                (0.0, 4.0, 0..120),
            ] {
                let piece = clips.trim(from, to, on_gpu);
                assert_eq!(
                    pictures(&piece),
                    expected.collect::<Vec<_>>(),
                    "{name} from {from} to {to}, on the graphics card: {on_gpu}"
                );
            }
        }
    }
}

#[test]
fn pictures_that_are_decoded_out_of_order_stay_in_order() {
    let open = [H264, &["-x264-params", "open-gop=1"]].concat();
    for video in [H264, &open, HEVC_OPEN] {
        let clips = Clips::new(video, "");
        for on_gpu in [true, false] {
            for (from, to, first, last) in [(1.21, 2.9, 36, 86), (0.95, 3.0, 28, 89)] {
                let shown = pictures(&clips.trim(from, to, on_gpu));
                let end = shown.last().copied().unwrap();
                assert_eq!(shown, (first..=end).collect::<Vec<_>>());
                assert!((last..=last + 4).contains(&end), "ends at {end}");
            }
        }
    }
}

#[test]
fn every_sound_track_stays_with_its_name_and_length() {
    let clips = Clips::new(HEVC, "");
    let piece = source::open(&clips.trim(1.21, 2.9, true)).unwrap();
    let names: Vec<_> = piece
        .streams()
        .iter()
        .skip(1)
        .map(|stream| {
            let seconds = source::seconds(stream.duration, stream.time_base);
            assert!((seconds - 1.69).abs() < 0.03, "{seconds}");
            let metadata = stream.metadata().unwrap();
            let name = metadata.get(c"handler_name", None, 0).unwrap();
            name.value().to_string_lossy().into_owned()
        })
        .collect();
    assert_eq!(names, NAMES);
}

#[test]
fn a_picture_that_stays_long_is_cut_at_the_right_moment() {
    // Nothing new between 1.2 and 2.2 seconds.
    let clips = Clips::new(HEVC, ",select='not(between(n,37,65))'");
    let piece = clips.trim(1.7, 3.0, true);
    assert_eq!(pictures(&piece)[..3], [36, 66, 67]);
    let times = times(&piece);
    assert!(times[0].abs() < 0.001);
    assert!((times[1] - 0.5).abs() < 0.001, "{}", times[1]);

    let piece = clips.trim(0.5, 1.7, true);
    assert_eq!(pictures(&piece), (15..37).collect::<Vec<_>>());
    let length = source::duration(&source::open(&piece).unwrap());
    assert!((length - 1.2).abs() < 0.03, "{length}");
}

#[test]
fn a_piece_can_be_trimmed_again() {
    for video in [HEVC, AV1] {
        let clips = Clips::new(video, "");
        let first = clips.trim(1.21, 3.5, true);
        let again = clips.dir.path().join("clip.mp4");
        std::fs::rename(&first, &again).unwrap();
        for (from, to, expected) in [(0.21, 1.5, 42..82), (1.31, 1.9, 75..94)] {
            let piece = clips.trim(from, to, true);
            assert_eq!(pictures(&piece), expected.collect::<Vec<_>>());
        }
    }
}

#[test]
fn hidden_pictures_before_the_start_stay_out() {
    let clips = Clips::new(HEVC, "");
    let hidden = clips.dir.path().join("hidden.mp4");
    let (from, to) = (clips.clip.to_str().unwrap(), hidden.to_str().unwrap());
    ffmpeg(&[
        "-ss", "0.5", "-i", from, "-map", "0", "-c", "copy", "-tag:v", "hvc1", to,
    ]);
    std::fs::rename(&hidden, &clips.clip).unwrap();
    assert_eq!(
        pictures(&clips.trim(0.0, 1.0, true)),
        (15..45).collect::<Vec<_>>()
    );
}

#[test]
fn nothing_is_left_when_it_does_not_work() {
    let clips = Clips::new(HEVC, "");
    let output = clips.dir.path().join("piece.mp4");
    let go = AtomicBool::new(false);
    let trim = |clip: &Path, from, to, stop: &AtomicBool| {
        let result = trim(clip, &output, from, to, stop);
        assert!(!output.exists());
        result
    };
    let stopped = trim(&clips.clip, 0.4, 3.0, &AtomicBool::new(true));
    assert!(matches!(stopped, Err(TrimError::Stopped)));
    for (from, to) in [(2.0, 2.0), (3.0, 1.0), (9.0, 12.0), (-1.0, 2.0)] {
        assert!(matches!(
            trim(&clips.clip, from, to, &go),
            Err(TrimError::Empty)
        ));
    }
    let broken = clips.dir.path().join("broken.mp4");
    std::fs::write(&broken, b"not a video").unwrap();
    assert!(trim(&broken, 0.0, 1.0, &go).is_err());
    assert!(trim(&clips.dir.path().join("gone.mp4"), 0.0, 1.0, &go).is_err());
}

#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_written_is_an_error() {
    let clips = Clips::new(AV1, NUMBERED);
    let output = clips.dir.path().join("full.mp4");
    let blocker = std::fs::File::create(&output).unwrap();
    blocker.lock().unwrap();
    let stop = AtomicBool::new(false);
    let result = trim_on(&clips.clip, &output, 0.5, 2.0, &stop, false);
    assert!(matches!(result, Err(TrimError::Write(_))), "{result:?}");
    drop(blocker);
    assert!(!output.exists());
}

#[test]
fn a_phone_video_stays_upright() {
    let clips = Clips::new(H264, "");
    let phone = clips.dir.path().join("phone.mp4");
    let (clip, turned) = (clips.clip.to_str().unwrap(), phone.to_str().unwrap());
    let turn = ["-display_rotation", "270", "-i", clip, "-c", "copy", turned];
    ffmpeg(&turn);
    let clips = Clips {
        clip: phone,
        ..clips
    };
    let turns = |clip: &Path| {
        let input = source::open(clip).unwrap();
        source::quarter_turns(&input.streams()[0])
    };
    assert_eq!(turns(&clips.clip), 1);
    assert_eq!(turns(&clips.trim(1.3, 3.0, false)), 1);

    let small = clips.dir.path().join("small.mp4");
    let stop = AtomicBool::new(false);
    let _turn = one_encoder();
    crate::shrink::shrink(&clips.clip, &small, ShrinkSettings::STANDARD, &stop).unwrap();
    assert_eq!(turns(&small), 1);
}
