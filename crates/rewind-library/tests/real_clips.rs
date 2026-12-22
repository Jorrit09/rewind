//! Runs against the clips on this computer and against thousands of generated clips.
//! `cargo test -p rewind-library --release -- --ignored --nocapture`

#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::fs;
use std::time::Instant;

use rewind_core::paths;
use rewind_library::{Filter, Library};

#[test]
#[ignore = "reads the clips folder of this computer"]
fn reads_every_clip_in_the_clips_folder() {
    let root = paths::default_output_dir();
    let mut library = Library::in_memory(&root).unwrap();
    let started = Instant::now();
    let changes = library.refresh().unwrap();
    println!("{} clips in {:?}", changes.added, started.elapsed());
    for clip in library.clips(&Filter::All).unwrap() {
        let video = clip.video.as_ref();
        println!(
            "{:<20} {:<45} {:>6.1} MB {:?}",
            clip.game.as_deref().unwrap_or("-"),
            clip.name,
            clip.size as f64 / 1e6,
            video.map(|v| (
                v.codec.fourcc().to_owned(),
                v.width,
                v.height,
                v.fps.round(),
                v.duration.as_secs_f32()
            ))
        );
        assert!(video.is_some(), "{} could not be read", clip.path.display());
    }
    for game in library.games().unwrap() {
        println!(
            "{}: {} clips, {:.1} MB",
            game.name,
            game.clips,
            game.bytes as f64 / 1e6
        );
    }
}

#[test]
#[ignore = "writes thousands of files and measures time"]
fn thousands_of_clips_stay_fast() {
    const GAMES: usize = 20;
    const PER_GAME: usize = 150;
    let source = fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/hevc-30fps-reserved.mp4"),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Clips");
    for game in 0..GAMES {
        let folder = root.join(format!("Game {game}"));
        fs::create_dir_all(&folder).unwrap();
        for clip in 0..PER_GAME {
            fs::write(
                folder.join(format!("Game {game} 2026-12-21 13-{clip:04}.mp4")),
                &source,
            )
            .unwrap();
        }
    }
    let index = dir.path().join("library.sqlite");
    let mut library = Library::open(&index, &root).unwrap();

    let started = Instant::now();
    let first = library.refresh().unwrap();
    let first_time = started.elapsed();
    assert_eq!(first.added, GAMES * PER_GAME);
    drop(library);

    let started = Instant::now();
    let mut library = Library::open(&index, &root).unwrap();
    let all = library.clips(&Filter::All).unwrap();
    let games = library.games().unwrap();
    let open_time = started.elapsed();
    assert_eq!(all.len(), GAMES * PER_GAME);
    assert_eq!(games.len(), GAMES);

    let started = Instant::now();
    assert!(library.refresh().unwrap().is_empty());
    let again_time = started.elapsed();

    let started = Instant::now();
    let one_game = library.clips(&Filter::Game("Game 7".to_owned())).unwrap();
    let game_time = started.elapsed();
    assert_eq!(one_game.len(), PER_GAME);

    println!(
        "{} clips: first scan {first_time:?}, open and list {open_time:?}, refresh without changes {again_time:?}, one game {game_time:?}",
        GAMES * PER_GAME
    );
}
