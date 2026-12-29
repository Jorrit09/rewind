use std::fs;
use std::path::PathBuf;

use rewind_core::thumbnail::Thumbnails;
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;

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
    source.set_format(ffi::AV_PIX_FMT_YUV420P);
    source.set_width(64);
    source.set_height(36);
    source.alloc_buffer().unwrap();
    assert!(canvas.draw(&source, 2, 0).is_err());
    canvas.draw(&source, 1, 0).unwrap();
    let mut tiny = AVFrame::new();
    tiny.set_format(ffi::AV_PIX_FMT_YUV420P);
    tiny.set_width(1);
    tiny.set_height(1);
    tiny.alloc_buffer().unwrap();
    assert!(canvas.draw(&tiny, 0, 0).is_err());
}

/// The red, green and blue in the middle of the tile that `luma`, `blue` and `red` become.
fn drawn_as(
    matrix: ffi::AVColorSpace,
    curve: ffi::AVColorTransferCharacteristic,
    [luma, blue, red]: [u8; 3],
) -> [i32; 3] {
    let mut source = AVFrame::new();
    source.set_format(ffi::AV_PIX_FMT_YUV420P);
    source.set_width(1280);
    source.set_height(720);
    source.alloc_buffer().unwrap();
    unsafe {
        (*source.as_mut_ptr()).colorspace = matrix;
        (*source.as_mut_ptr()).color_trc = curve;
        for (plane, value, rows) in [(0, luma, 720), (1, blue, 360), (2, red, 360)] {
            let size = source.linesize[plane] as usize * rows;
            std::ptr::write_bytes(source.data[plane], value, size);
        }
    }
    let mut canvas = Canvas::new(64, 36, 1).unwrap();
    canvas.draw(&source, 0, 0).unwrap();
    let frame = canvas.frame();
    let [luma, blue, red] = [(0, 32, 18), (1, 16, 9), (2, 16, 9)].map(|(plane, x, y)| unsafe {
        f64::from(*frame.data[plane].offset(y * frame.linesize[plane] as isize + x))
    });
    let (blue, red) = (blue - 128.0, red - 128.0);
    [
        luma + 1.402 * red,
        luma - 0.344 * blue - 0.714 * red,
        luma + 1.772 * blue,
    ]
    .map(|part| part.clamp(0.0, 255.0).round() as i32)
}

fn close(found: [i32; 3], expected: [i32; 3]) {
    let off = found.iter().zip(expected).any(|(a, b)| (a - b).abs() > 6);
    assert!(!off, "{found:?} is not {expected:?}");
}

#[test]
fn every_way_to_store_colors_gives_the_same_picture() {
    let plain = ffi::AVCOL_TRC_BT709;
    close(
        drawn_as(ffi::AVCOL_SPC_BT470BG, plain, [81, 90, 240]),
        [255, 0, 0],
    );
    close(
        drawn_as(ffi::AVCOL_SPC_BT709, plain, [63, 102, 240]),
        [255, 0, 0],
    );
    close(
        drawn_as(ffi::AVCOL_SPC_BT709, plain, [173, 42, 26]),
        [0, 255, 0],
    );
    close(
        drawn_as(ffi::AVCOL_SPC_UNSPECIFIED, plain, [63, 102, 240]),
        [255, 0, 0],
    );
}

#[test]
fn hdr_video_gets_normal_brightness() {
    let wide = ffi::AVCOL_SPC_BT2020_NCL;
    close(
        drawn_as(wide, ffi::AVCOL_TRC_SMPTE2084, [143, 128, 128]),
        [231, 231, 231],
    );
    close(
        drawn_as(wide, ffi::AVCOL_TRC_ARIB_STD_B67, [180, 128, 128]),
        [231, 231, 231],
    );
    close(
        drawn_as(wide, ffi::AVCOL_TRC_SMPTE2084, [16, 128, 128]),
        [0, 0, 0],
    );
}
