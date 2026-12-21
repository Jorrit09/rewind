//! Makes the pictures of every clip on this computer into a temporary folder and times it.
//! `cargo test -p rewind-media --release --test thumbnails -- --ignored --nocapture`

#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::fs;
use std::time::Instant;

use rewind_core::paths;
use rewind_core::thumbnail::Thumbnails;
use rewind_media::make_thumbnails;

#[test]
#[ignore = "reads the clips folder of this computer"]
fn makes_pictures_for_every_clip_in_the_clips_folder() {
    let out = tempfile::tempdir().unwrap();
    let mut clips: Vec<_> = fs::read_dir(paths::default_output_dir())
        .unwrap()
        .flatten()
        .filter_map(|game| fs::read_dir(game.path()).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "mp4"))
        .collect();
    clips.sort();
    let started = Instant::now();
    for clip in &clips {
        let thumbnails = Thumbnails::of_clip(out.path(), clip).unwrap();
        let one = Instant::now();
        make_thumbnails(clip, &thumbnails).unwrap();
        println!(
            "{:>6.0} ms {}",
            one.elapsed().as_secs_f64() * 1000.0,
            clip.display()
        );
        assert!(thumbnails.exist());
    }
    println!("{} clips in {:?}", clips.len(), started.elapsed());
}
