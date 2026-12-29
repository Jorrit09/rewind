#![allow(clippy::unwrap_used)]

use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rewind_library::{Filter, Library, Repair};
use rusqlite::Connection;

struct Setup {
    _dir: tempfile::TempDir,
    index: PathBuf,
    clips: PathBuf,
}

/// Two clips, of which "Game/best.mp4" is a favorite, in an index that is closed again.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let clips = dir.path().join("clips");
    fs::create_dir_all(clips.join("Game")).unwrap();
    fs::write(clips.join("Game/best.mp4"), b"the best clip").unwrap();
    fs::write(clips.join("Game/other.mp4"), b"other").unwrap();
    let index = dir.path().join("library.sqlite");
    let mut library = Library::open(&index, &clips).unwrap();
    library.refresh().unwrap();
    library
        .set_favorite(&clips.join("Game").join("best.mp4"), true)
        .unwrap();
    drop(library);
    Setup {
        _dir: dir,
        index,
        clips,
    }
}

fn favorites(library: &Library) -> Vec<String> {
    let clips = library.clips(&Filter::Favorites).unwrap();
    clips.into_iter().map(|clip| clip.name).collect()
}

fn reopened(setup: &Setup) -> Library {
    let mut library = Library::open(&setup.index, &setup.clips).unwrap();
    library.refresh().unwrap();
    library
}

/// Overwrites everything but the first page, as a bad sector or a power cut can do.
fn damage(index: &Path) {
    let mut file = File::options().write(true).open(index).unwrap();
    let size = file.metadata().unwrap().len();
    file.seek(SeekFrom::Start(4096)).unwrap();
    file.write_all(&vec![0xAA; usize::try_from(size - 4096).unwrap()])
        .unwrap();
}

#[test]
fn favorites_come_back_with_their_clips() {
    let setup = setup();
    let away = setup.clips.with_file_name("away");
    fs::rename(&setup.clips, &away).unwrap();
    fs::create_dir_all(&setup.clips).unwrap();
    assert!(favorites(&reopened(&setup)).is_empty());

    fs::remove_dir(&setup.clips).unwrap();
    fs::rename(&away, &setup.clips).unwrap();
    assert_eq!(favorites(&reopened(&setup)), ["best"]);
}

#[test]
fn a_damaged_index_is_repaired_with_its_favorites() {
    let setup = setup();
    damage(&setup.index);
    let library = reopened(&setup);
    assert_eq!(library.repair(), Some(Repair::Restored));
    assert_eq!(library.totals().unwrap().clips, 2);
    assert_eq!(favorites(&library), ["best"]);
    drop(library);
    assert_eq!(reopened(&setup).repair(), None);
}

#[test]
fn a_damaged_index_with_a_damaged_backup_starts_over() {
    let setup = setup();
    damage(&setup.index);
    damage(&setup.index.with_file_name("library.sqlite.backup"));
    let library = reopened(&setup);
    assert_eq!(library.repair(), Some(Repair::StartedOver));
    assert_eq!(library.totals().unwrap().clips, 2);
    assert!(favorites(&library).is_empty());
}

#[test]
fn an_index_that_is_gone_comes_back_from_its_backup() {
    let setup = setup();
    fs::remove_file(&setup.index).unwrap();
    assert_eq!(favorites(&reopened(&setup)), ["best"]);
}

#[test]
fn an_index_that_was_left_empty_comes_back_from_its_backup() {
    let setup = setup();
    fs::write(&setup.index, b"").unwrap();
    let library = reopened(&setup);
    assert_eq!(library.repair(), Some(Repair::Restored));
    assert_eq!(favorites(&library), ["best"]);
}

#[test]
fn a_favorite_that_was_taken_off_stays_off_after_a_repair() {
    let setup = setup();
    let best = setup.clips.join("Game").join("best.mp4");
    reopened(&setup).set_favorite(&best, false).unwrap();
    damage(&setup.index);
    assert!(favorites(&reopened(&setup)).is_empty());
}

#[test]
fn a_new_clip_with_the_name_of_a_forgotten_one_is_no_favorite() {
    let setup = setup();
    let best = setup.clips.join("Game").join("best.mp4");
    let mut library = reopened(&setup);
    fs::remove_file(&best).unwrap();
    library.forget(&best).unwrap();
    library.refresh().unwrap();
    fs::write(&best, b"another clip").unwrap();
    library.refresh().unwrap();
    assert!(favorites(&library).is_empty());
}

#[test]
fn an_index_of_another_version_keeps_its_favorites() {
    let setup = setup();
    let db = Connection::open(&setup.index).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    drop(db);
    assert_eq!(favorites(&reopened(&setup)), ["best"]);
}

#[test]
fn an_index_that_is_in_use_is_left_alone() {
    let setup = setup();
    let in_use = File::options()
        .read(true)
        .share_mode(0)
        .open(&setup.index)
        .unwrap();
    assert!(Library::open(&setup.index, &setup.clips).is_err());
    drop(in_use);
    assert_eq!(favorites(&reopened(&setup)), ["best"]);
}
