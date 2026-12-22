use std::fs;
use std::path::PathBuf;

use rewind_core::thumbnail::Thumbnails;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::AVFrame;

use super::*;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rewind-library/tests/fixtures")
        .join(name)
}

fn size(picture: &Path) -> (i32, i32) {
    let input = AVFormatContextInput::open(&c_path(picture).unwrap()).unwrap();
    let codecpar = input.streams()[0].codecpar();
    (codecpar.width, codecpar.height)
}

fn check(thumbnails: &Thumbnails) {
    assert!(thumbnails.exist());
    assert_eq!(size(&thumbnails.poster), (640, 360));
    assert_eq!(size(&thumbnails.strip), (320 * 10, 180));
    let leftovers = fs::read_dir(thumbnails.poster.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn makes_a_poster_and_a_strip() {
    let dir = tempfile::tempdir().unwrap();
    for (clip, on_gpu) in [
        ("av1-60fps.mp4", true),
        ("av1-60fps.mp4", false),
        ("hevc-30fps-reserved.mp4", true),
        ("hevc-30fps-reserved.mp4", false),
    ] {
        let thumbnails = Thumbnails::new(&dir.path().join("thumbnails"), 1, i64::from(on_gpu));
        make(&fixture(clip), &thumbnails, on_gpu).unwrap();
        check(&thumbnails);
        make(&fixture(clip), &thumbnails, on_gpu).unwrap();
        check(&thumbnails);
    }
}

#[test]
fn a_file_without_video_makes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let thumbnails = Thumbnails::new(dir.path(), 1, 1);
    let broken = dir.path().join("broken.mp4");
    fs::write(&broken, b"not a video").unwrap();
    assert!(make_thumbnails(&broken, &thumbnails).is_err());
    assert!(make_thumbnails(&dir.path().join("missing.mp4"), &thumbnails).is_err());
    let real = fs::read(fixture("av1-60fps.mp4")).unwrap();
    let cut = dir.path().join("cut.mp4");
    fs::write(&cut, &real[..600]).unwrap();
    assert!(make_thumbnails(&cut, &thumbnails).is_err());
    assert!(!thumbnails.poster.exists() && !thumbnails.strip.exists());
}

#[test]
fn slots_are_spread_over_the_clip() {
    assert_eq!(slot_time(10_000_000, 0), 500_000);
    assert_eq!(slot_time(10_000_000, 9), 9_500_000);
    assert_eq!(slot_time(0, 5), 0);
}

#[test]
fn drawing_outside_the_canvas_or_from_a_tiny_frame_is_an_error() {
    let mut canvas = Canvas::new(32, 18, 2).unwrap();
    let mut source = AVFrame::new();
    source.set_format(rsmpeg::ffi::AV_PIX_FMT_YUV420P);
    source.set_width(64);
    source.set_height(36);
    source.alloc_buffer().unwrap();
    assert!(canvas.draw(&source, 2).is_err());
    canvas.draw(&source, 1).unwrap();
    let mut tiny = AVFrame::new();
    tiny.set_format(rsmpeg::ffi::AV_PIX_FMT_YUV420P);
    tiny.set_width(1);
    tiny.set_height(1);
    tiny.alloc_buffer().unwrap();
    assert!(canvas.draw(&tiny, 0).is_err());
}
