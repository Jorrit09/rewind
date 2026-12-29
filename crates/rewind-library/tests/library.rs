#![allow(clippy::unwrap_used)]

use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rewind_library::{Changes, Codec, Filter, GameSummary, Library, LibraryError, move_clips};

fn fixture() -> Vec<u8> {
    fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("av1-60fps.mp4"),
    )
    .unwrap()
}

fn clip(root: &Path, relative: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, fixture()).unwrap();
    path
}

fn changes(added: usize, removed: usize, updated: usize) -> Changes {
    Changes {
        added,
        removed,
        updated,
    }
}

fn names(library: &Library, filter: &Filter) -> Vec<String> {
    let mut names: Vec<String> = library
        .clips(filter)
        .unwrap()
        .into_iter()
        .map(|clip| clip.name)
        .collect();
    names.sort();
    names
}

#[test]
fn an_empty_folder_has_no_clips() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = Library::in_memory(dir.path()).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(0, 0, 0));
    assert!(library.clips(&Filter::All).unwrap().is_empty());
    assert!(library.games().unwrap().is_empty());
    assert_eq!(library.totals().unwrap().clips, 0);
}

#[test]
fn finds_clips_in_game_folders_and_ignores_everything_else() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    clip(
        root,
        "Rocket League®/Rocket League® 2026-12-20 13-24-43.mp4",
    );
    clip(root, "Desktop/Desktop 2026-12-20 13-01-20.mp4");
    clip(root, "Counter-Strike 2/Ace 🔥 (2).MP4");
    clip(root, "Loose clip.mp4");
    clip(root, "Desktop/Too deep/Hidden.mp4");
    fs::write(root.join("Desktop/Saving.mp4.part"), b"partial").unwrap();
    fs::write(root.join("Desktop/Big.mp4.shrinking"), b"partial").unwrap();
    fs::write(root.join("Desktop/notes.txt"), b"text").unwrap();
    fs::write(root.join("Desktop/.mp4"), b"no name").unwrap();
    fs::create_dir_all(root.join("Folder.mp4")).unwrap();

    let mut library = Library::in_memory(root).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(4, 0, 0));
    assert_eq!(
        names(&library, &Filter::All),
        [
            "Ace 🔥 (2)",
            "Desktop 2026-12-20 13-01-20",
            "Loose clip",
            "Rocket League® 2026-12-20 13-24-43",
        ]
    );
    let loose = library.get(&root.join("Loose clip.mp4")).unwrap().unwrap();
    assert_eq!(loose.game, None);
    let rocket = &library
        .clips(&Filter::Game("Rocket League®".to_owned()))
        .unwrap()[0];
    assert_eq!(rocket.game.as_deref(), Some("Rocket League®"));
    assert_eq!(
        rocket.path,
        root.join("Rocket League®")
            .join("Rocket League® 2026-12-20 13-24-43.mp4")
    );
    let video = rocket.video.as_ref().unwrap();
    assert_eq!(video.codec, Codec::Av1);
    assert_eq!((video.width, video.height), (160, 90));
}

#[test]
fn a_second_refresh_reads_nothing_and_changes_are_picked_up() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    let b = clip(root, "Game/B.mp4");
    let mut library = Library::in_memory(root).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(2, 0, 0));
    assert!(library.refresh().unwrap().is_empty());

    fs::write(&a, b"shrunk to something else").unwrap();
    fs::remove_file(&b).unwrap();
    clip(root, "Other/C.mp4");
    assert_eq!(library.refresh().unwrap(), changes(1, 1, 1));
    let a = library.get(&a).unwrap().unwrap();
    assert_eq!(a.size, 24);
    assert_eq!(a.video, None);
    assert_eq!(library.get(&b).unwrap(), None);
}

#[test]
fn unreadable_files_are_still_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("Game")).unwrap();
    fs::write(root.join("Game/Broken.mp4"), b"not a video").unwrap();
    fs::write(root.join("Game/Empty.mp4"), b"").unwrap();
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    let clips = library.clips(&Filter::All).unwrap();
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().all(|clip| clip.video.is_none()));
}

#[test]
fn favorites_are_filtered_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    clip(root, "Game/B.mp4");
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&a, true).unwrap();
    assert_eq!(names(&library, &Filter::Favorites), ["A"]);
    assert_eq!(library.totals().unwrap().favorites, 1);
    library.set_favorite(&a, false).unwrap();
    assert!(names(&library, &Filter::Favorites).is_empty());
    assert!(matches!(
        library.set_favorite(&root.join("Game/Missing.mp4"), true),
        Err(LibraryError::NotInLibrary(_))
    ));
    assert!(matches!(
        library.set_favorite(Path::new("C:/elsewhere/A.mp4"), true),
        Err(LibraryError::NotInLibrary(_))
    ));
}

#[test]
fn a_favorite_renamed_or_moved_outside_rewind_stays_a_favorite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&a, true).unwrap();

    let renamed = root.join("Game/Best goal.mp4");
    fs::rename(&a, &renamed).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(1, 1, 0));
    assert!(library.get(&renamed).unwrap().unwrap().favorite);

    fs::create_dir_all(root.join("Other")).unwrap();
    let moved = root.join("Other/Best goal.mp4");
    fs::rename(&renamed, &moved).unwrap();
    library.refresh().unwrap();
    let moved = library.get(&moved).unwrap().unwrap();
    assert!(moved.favorite);
    assert_eq!(moved.game.as_deref(), Some("Other"));
}

#[test]
fn renaming_changes_the_file_and_keeps_the_favorite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    let b = clip(root, "Game/B.mp4");
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&a, true).unwrap();

    let renamed = library.rename(&a, "  Triple save: in/overtime?  ").unwrap();
    assert_eq!(
        renamed,
        root.join("Game").join("Triple save in overtime.mp4")
    );
    assert!(renamed.exists() && !a.exists());
    let clip = library.get(&renamed).unwrap().unwrap();
    assert!(clip.favorite);
    assert_eq!(clip.name, "Triple save in overtime");
    assert!(library.refresh().unwrap().is_empty());

    let numbered = library.rename(&renamed, "B").unwrap();
    assert_eq!(numbered, root.join("Game").join("B (2).mp4"));
    assert!(b.exists() && numbered.exists());
    let lower = library.rename(&numbered, "b").unwrap();
    assert_eq!(lower.file_name().unwrap(), "b (2).mp4");
    let renamed = library.rename(&lower, "Triple save in overtime").unwrap();
    assert_eq!(
        library.rename(&renamed, "Triple save in overtime").unwrap(),
        renamed
    );

    let cased = library.rename(&renamed, "TRIPLE SAVE IN OVERTIME").unwrap();
    assert_eq!(cased.file_name().unwrap(), "TRIPLE SAVE IN OVERTIME.mp4");
    assert_eq!(
        names(&library, &Filter::All),
        ["B", "TRIPLE SAVE IN OVERTIME"]
    );

    let fallback = library.rename(&cased, "???").unwrap();
    assert_eq!(fallback.file_name().unwrap(), "Clip.mp4");
    assert!(matches!(
        library.rename(&root.join("Game/Gone.mp4"), "X"),
        Err(LibraryError::NotInLibrary(_))
    ));
}

#[test]
fn a_taken_name_gets_the_next_free_number() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    clip(root, "Game/Goal.mp4");
    clip(root, "Game/Goal (2).mp4");
    clip(root, "Other/Goal.mp4");
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();

    let renamed = library.rename(&a, "Goal").unwrap();
    assert_eq!(renamed, root.join("Game").join("Goal (3).mp4"));
    assert_eq!(library.get(&renamed).unwrap().unwrap().name, "Goal (3)");
}

#[test]
fn games_are_summed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    clip(root, "rocket league/A.mp4");
    clip(root, "Apex/A.mp4");
    clip(root, "Apex/B.mp4");
    clip(root, "Loose.mp4");
    let size = fixture().len() as u64;
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    assert_eq!(
        library.games().unwrap(),
        [
            GameSummary {
                name: "Apex".to_owned(),
                clips: 2,
                bytes: 2 * size,
            },
            GameSummary {
                name: "rocket league".to_owned(),
                clips: 1,
                bytes: size,
            },
        ]
    );
    let totals = library.totals().unwrap();
    assert_eq!((totals.clips, totals.bytes), (4, 4 * size));
}

#[cfg(windows)]
fn clip_at(root: &Path, relative: &str, minutes: u64) -> PathBuf {
    let path = clip(root, relative);
    set_times(&path, minutes, minutes);
    path
}

#[cfg(windows)]
fn set_times(path: &Path, created: u64, modified: u64) {
    use std::os::windows::fs::FileTimesExt;

    let at = |minutes| SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + minutes * 60);
    let times = FileTimes::new()
        .set_created(at(created))
        .set_modified(at(modified));
    let file = File::options().write(true).open(path).unwrap();
    file.set_times(times).unwrap();
}

#[cfg(windows)]
#[test]
fn a_copied_clip_keeps_the_day_it_was_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let copied = clip(root, "Game/Copied.mp4");
    set_times(&copied, 20, 5);
    clip_at(root, "Game/Other.mp4", 10);
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    let clips = library.clips(&Filter::All).unwrap();
    assert_eq!(clips[1].name, "Copied");
    assert_eq!(clips[1].recorded_ms, 1_800_000_300_000);
}

#[cfg(windows)]
#[test]
fn a_known_clip_gets_its_new_day_and_stays_a_favorite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = clip_at(root, "Game/A.mp4", 20);
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&path, true).unwrap();
    set_times(&path, 5, 20);
    assert_eq!(library.refresh().unwrap(), changes(0, 0, 1));
    let clips = library.clips(&Filter::Favorites).unwrap();
    assert_eq!(clips[0].recorded_ms, 1_800_000_300_000);
    assert_eq!(library.refresh().unwrap(), changes(0, 0, 0));
}

#[cfg(windows)]
#[test]
fn games_with_the_newest_clip_come_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    clip_at(root, "Apex/A.mp4", 0);
    clip_at(root, "Apex/B.mp4", 5);
    clip_at(root, "Desktop/A.mp4", 20);
    clip_at(root, "rocket league/A.mp4", 10);
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    let games: Vec<String> = library
        .games()
        .unwrap()
        .into_iter()
        .map(|game| game.name)
        .collect();
    assert_eq!(games, ["Desktop", "rocket league", "Apex"]);
}

#[cfg(windows)]
#[test]
fn newest_clips_come_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, minutes) in [("Old", 0), ("Newest", 20), ("Middle", 10)] {
        clip_at(root, &format!("Game/{name}.mp4"), minutes);
    }
    let mut library = Library::in_memory(root).unwrap();
    library.refresh().unwrap();
    let clips = library.clips(&Filter::All).unwrap();
    let order: Vec<&str> = clips.iter().map(|clip| clip.name.as_str()).collect();
    assert_eq!(order, ["Newest", "Middle", "Old"]);
    assert_eq!(clips[0].recorded_ms, 1_800_001_200_000);
    assert_eq!(clips[0].modified_ms, 1_800_001_200_000);
    let thumbnails_dir = Path::new("thumbnails");
    assert_eq!(
        clips[0].thumbnails(thumbnails_dir),
        rewind_core::thumbnail::Thumbnails::of_clip(thumbnails_dir, &clips[0].path).unwrap()
    );
}

#[test]
fn a_missing_clips_folder_keeps_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Drive");
    let index = dir.path().join("index").join("library.sqlite");
    let a = clip(&root, "Game/A.mp4");
    let mut library = Library::open(&index, &root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&a, true).unwrap();
    drop(library);

    fs::rename(&root, dir.path().join("Unplugged")).unwrap();
    let mut library = Library::open(&index, &root).unwrap();
    assert!(matches!(
        library.refresh(),
        Err(LibraryError::RootMissing(_))
    ));
    assert_eq!(names(&library, &Filter::Favorites), ["A"]);

    fs::rename(dir.path().join("Unplugged"), &root).unwrap();
    assert!(library.refresh().unwrap().is_empty());
    assert!(library.get(&a).unwrap().unwrap().favorite);
}

#[test]
fn another_clips_folder_starts_a_new_index() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("library.sqlite");
    let first = dir.path().join("First");
    let second = dir.path().join("Second");
    clip(&first, "Game/A.mp4");
    clip(&second, "Game/B.mp4");
    let mut library = Library::open(&index, &first).unwrap();
    library.refresh().unwrap();
    drop(library);
    let mut library = Library::open(&index, &second).unwrap();
    assert!(library.clips(&Filter::All).unwrap().is_empty());
    library.refresh().unwrap();
    assert_eq!(names(&library, &Filter::All), ["B"]);
}

#[test]
fn a_broken_index_file_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("library.sqlite");
    let root = dir.path().join("Clips");
    clip(&root, "Game/A.mp4");
    fs::write(&index, vec![0x42; 8192]).unwrap();
    let mut library = Library::open(&index, &root).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(1, 0, 0));
}

#[test]
fn an_index_from_an_older_version_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("library.sqlite");
    let root = dir.path().join("Clips");
    clip(&root, "Game/A.mp4");
    {
        let db = rusqlite::Connection::open(&index).unwrap();
        db.execute_batch("CREATE TABLE clips (path TEXT); PRAGMA user_version = 0;")
            .unwrap();
    }
    let mut library = Library::open(&index, &root).unwrap();
    assert_eq!(library.refresh().unwrap(), changes(1, 0, 0));
}

#[test]
fn the_index_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("library.sqlite");
    let root = dir.path().join("Clips");
    let a = clip(&root, "Game/A.mp4");
    let mut library = Library::open(&index, &root).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&a, true).unwrap();
    drop(library);
    let mut library = Library::open(&index, &root).unwrap();
    assert!(library.get(&a).unwrap().unwrap().favorite);
    assert!(library.refresh().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn a_clip_that_is_locked_during_a_refresh_is_read_on_the_next_one() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = clip(root, "Game/A.mp4");
    let mut library = Library::in_memory(root).unwrap();
    {
        let _locked = File::options().read(true).share_mode(0).open(&a).unwrap();
        assert_eq!(library.refresh().unwrap(), changes(1, 0, 0));
        assert_eq!(library.get(&a).unwrap().unwrap().video, None);
    }
    assert_eq!(library.refresh().unwrap(), changes(0, 0, 1));
    assert!(library.get(&a).unwrap().unwrap().video.is_some());
    assert!(library.refresh().unwrap().is_empty());
}

#[test]
fn favorites_follow_their_clips_to_another_folder_and_survive_a_visit_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let (old, new) = (dir.path().join("old"), dir.path().join("new"));
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let index = dir.path().join("library.sqlite");
    let favorite = clip(&old, "Game/best.mp4");
    clip(&old, "Game/other.mp4");
    let mut library = Library::open(&index, &old).unwrap();
    library.refresh().unwrap();
    library.set_favorite(&favorite, true).unwrap();

    library.change_root(&new, true).unwrap();
    drop(library);
    let mut library = Library::open(&index, &new).unwrap();
    assert_eq!(library.moving_from().unwrap(), Some(old.clone()));
    move_clips(&old, &new, |_| true).unwrap();
    library.refresh().unwrap();
    library.finish_moving().unwrap();
    assert_eq!(library.moving_from().unwrap(), None);
    assert_eq!(names(&library, &Filter::Favorites), ["best"]);
    assert_eq!(names(&library, &Filter::All), ["best", "other"]);

    library.change_root(&elsewhere, false).unwrap();
    library.refresh().unwrap();
    assert!(names(&library, &Filter::All).is_empty());
    library.change_root(&new, false).unwrap();
    library.refresh().unwrap();
    assert_eq!(names(&library, &Filter::Favorites), ["best"]);
    library
        .set_favorite(&new.join("Game").join("best.mp4"), false)
        .unwrap();
    library.refresh().unwrap();
    assert!(names(&library, &Filter::Favorites).is_empty());
}
