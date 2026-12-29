use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::clip::{Codec, Filter, GameSummary, Totals, VideoInfo};
use crate::scan::DiskClip;

const SCHEMA_VERSION: i32 = 1;
const ROOT_KEY: &str = "root";
const MOVING_FROM_KEY: &str = "moving_from";

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE clips (
    path TEXT PRIMARY KEY,
    game TEXT,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_ms INTEGER NOT NULL,
    recorded_ms INTEGER NOT NULL,
    duration_ms INTEGER,
    width INTEGER,
    height INTEGER,
    fps REAL,
    codec TEXT,
    favorite INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX clips_recorded ON clips (recorded_ms DESC);
CREATE INDEX clips_game ON clips (game, recorded_ms DESC);
";

/// Favorites of clips that are not there now: in another clips folder, or gone for a while.
const KEPT_FAVORITES: &str = "
CREATE TABLE IF NOT EXISTS kept_favorites (
    root TEXT NOT NULL,
    path TEXT NOT NULL,
    PRIMARY KEY (root, path)
);
";

const CLIP_COLUMNS: &str = "path, game, name, size, recorded_ms, duration_ms, width, height, fps, codec, favorite, modified_ms";

pub struct Index {
    db: Connection,
}

pub struct Stored {
    pub size: u64,
    pub modified_ms: i64,
    pub recorded_ms: i64,
    pub favorite: bool,
}

pub struct Entry {
    pub path: String,
    pub game: Option<String>,
    pub name: String,
    pub size: u64,
    pub recorded_ms: i64,
    pub modified_ms: i64,
    pub video: Option<VideoInfo>,
    pub favorite: bool,
}

impl Index {
    pub fn open(file: &Path) -> rusqlite::Result<Self> {
        Self::prepare(Connection::open(file)?)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> rusqlite::Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(KEPT_FAVORITES)?;
            // Fails for an index without favorites, such as a new one.
            let _ = tx.execute(
                "INSERT OR IGNORE INTO kept_favorites (root, path)
                 SELECT meta.value, clips.path FROM clips, meta
                 WHERE meta.key = ?1 AND clips.favorite = 1",
                [ROOT_KEY],
            );
            tx.execute_batch("DROP TABLE IF EXISTS clips; DROP TABLE IF EXISTS meta;")?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        db.execute_batch(KEPT_FAVORITES)?;
        Ok(Self { db })
    }

    /// Reads the whole file, as damage shows only where it is read.
    pub fn check(&self) -> rusqlite::Result<()> {
        let found: String = self
            .db
            .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if found == "ok" {
            return Ok(());
        }
        let damaged = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
        Err(rusqlite::Error::SqliteFailure(damaged, Some(found)))
    }

    /// Writes a copy of the index to a file that does not exist yet.
    pub fn copy_to(&self, file: &Path) -> rusqlite::Result<()> {
        self.db
            .execute("VACUUM INTO ?1", [file.to_string_lossy()])
            .map(|_| ())
    }

    pub fn root(&self) -> rusqlite::Result<Option<String>> {
        self.meta(ROOT_KEY)
    }

    /// The clips folder whose clips still have to be moved to the current one.
    pub fn moving_from(&self) -> rusqlite::Result<Option<String>> {
        self.meta(MOVING_FROM_KEY)
    }

    pub fn set_moving_from(&self, root: Option<&str>) -> rusqlite::Result<()> {
        match root {
            Some(root) => set_meta(&self.db, MOVING_FROM_KEY, root),
            None => self
                .db
                .execute("DELETE FROM meta WHERE key = ?1", [MOVING_FROM_KEY])
                .map(|_| ()),
        }
    }

    fn meta(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
    }

    /// Points the index at another clips folder. The favorites of the old folder are kept
    /// for when it is used again, and also for the new folder when the clips move along.
    pub fn set_root(&mut self, root: &str, moving: bool) -> rusqlite::Result<()> {
        let old = self.root()?;
        let tx = self.db.transaction()?;
        for keep_for in old.iter().map(String::as_str).chain(moving.then_some(root)) {
            tx.execute(
                "INSERT OR IGNORE INTO kept_favorites (root, path)
                 SELECT ?1, path FROM clips WHERE favorite = 1",
                [keep_for],
            )?;
        }
        tx.execute("DELETE FROM clips", [])?;
        set_meta(&tx, ROOT_KEY, root)?;
        if let (true, Some(old)) = (moving, &old) {
            set_meta(&tx, MOVING_FROM_KEY, old)?;
        } else {
            tx.execute("DELETE FROM meta WHERE key = ?1", [MOVING_FROM_KEY])?;
        }
        tx.commit()
    }

    pub fn kept_favorites(&self, root: &str) -> rusqlite::Result<HashSet<String>> {
        let mut statement = self
            .db
            .prepare_cached("SELECT path FROM kept_favorites WHERE root = ?1")?;
        statement.query_map([root], |row| row.get(0))?.collect()
    }

    pub fn stored(&self) -> rusqlite::Result<Vec<(String, Stored)>> {
        let mut statement = self
            .db
            .prepare_cached("SELECT path, size, modified_ms, recorded_ms, favorite FROM clips")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get(0)?,
                Stored {
                    size: row.get(1)?,
                    modified_ms: row.get(2)?,
                    recorded_ms: row.get(3)?,
                    favorite: row.get(4)?,
                },
            ))
        })?;
        rows.collect()
    }

    pub fn transaction(&mut self) -> rusqlite::Result<Transaction<'_>> {
        self.db.transaction()
    }

    pub fn clips(&self, filter: &Filter) -> rusqlite::Result<Vec<Entry>> {
        let (condition, game) = match filter {
            Filter::All => ("?1 IS NULL", None),
            Filter::Favorites => ("favorite = 1 AND ?1 IS NULL", None),
            Filter::Game(game) => ("game = ?1", Some(game.as_str())),
        };
        let sql = format!(
            "SELECT {CLIP_COLUMNS} FROM clips WHERE {condition} ORDER BY recorded_ms DESC, name"
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        statement.query_map([game], read_row)?.collect()
    }

    pub fn clip(&self, path: &str) -> rusqlite::Result<Option<Entry>> {
        let sql = format!("SELECT {CLIP_COLUMNS} FROM clips WHERE path = ?1");
        self.db.query_row(&sql, [path], read_row).optional()
    }

    pub fn games(&self) -> rusqlite::Result<Vec<GameSummary>> {
        let mut statement = self.db.prepare_cached(
            "SELECT game, COUNT(*), SUM(size) FROM clips WHERE game IS NOT NULL
             GROUP BY game ORDER BY MAX(recorded_ms) DESC, game COLLATE NOCASE",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(GameSummary {
                name: row.get(0)?,
                clips: row.get(1)?,
                bytes: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    pub fn totals(&self) -> rusqlite::Result<Totals> {
        self.db.query_row(
            "SELECT COUNT(*), COALESCE(SUM(favorite), 0), COALESCE(SUM(size), 0) FROM clips",
            [],
            |row| {
                Ok(Totals {
                    clips: row.get(0)?,
                    favorites: row.get(1)?,
                    bytes: row.get(2)?,
                })
            },
        )
    }

    pub fn set_favorite(&self, path: &str, favorite: bool) -> rusqlite::Result<bool> {
        let changed = self.db.execute(
            "UPDATE clips SET favorite = ?2 WHERE path = ?1",
            params![path, favorite],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_clip(&self, path: &str) -> rusqlite::Result<()> {
        self.db
            .execute("DELETE FROM clips WHERE path = ?1", [path])
            .map(|_| ())
    }

    pub fn move_clip(&self, from: &str, to: &str, name: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE clips SET path = ?2, name = ?3 WHERE path = ?1",
            params![from, to, name],
        )?;
        Ok(())
    }
}

fn set_meta(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

pub fn keep_favorite(tx: &Transaction<'_>, root: &str, path: &str) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO kept_favorites (root, path) VALUES (?1, ?2)",
        params![root, path],
    )?;
    Ok(())
}

pub fn forget_kept_favorite(tx: &Transaction<'_>, root: &str, path: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM kept_favorites WHERE root = ?1 AND path = ?2",
        params![root, path],
    )?;
    Ok(())
}

pub fn remove(tx: &Transaction<'_>, path: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM clips WHERE path = ?1", [path])?;
    Ok(())
}

pub fn upsert(
    tx: &Transaction<'_>,
    path: &str,
    clip: &DiskClip,
    video: Option<&VideoInfo>,
    favorite: bool,
) -> rusqlite::Result<()> {
    let mut statement = tx.prepare_cached(
        "INSERT OR REPLACE INTO clips
         (path, game, name, size, modified_ms, recorded_ms,
          duration_ms, width, height, fps, codec, favorite)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?;
    statement.execute(params![
        path,
        clip.game,
        clip.name,
        clip.size,
        clip.modified_ms,
        clip.recorded_ms,
        video.map(|v| i64::try_from(v.duration.as_millis()).unwrap_or(i64::MAX)),
        video.map(|v| v.width),
        video.map(|v| v.height),
        video.map(|v| f64::from(v.fps)),
        video.map(|v| v.codec.fourcc()),
        favorite,
    ])?;
    Ok(())
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let duration_ms: Option<u64> = row.get(5)?;
    let width: Option<u32> = row.get(6)?;
    let height: Option<u32> = row.get(7)?;
    let fps: Option<f64> = row.get(8)?;
    let codec: Option<String> = row.get(9)?;
    let video = match (duration_ms, width, height, fps, codec) {
        (Some(ms), Some(width), Some(height), Some(fps), Some(codec)) => Some(VideoInfo {
            duration: Duration::from_millis(ms),
            width,
            height,
            fps: fps as f32,
            codec: Codec::from_fourcc(fourcc(&codec)),
        }),
        _ => None,
    };
    Ok(Entry {
        path: row.get(0)?,
        game: row.get(1)?,
        name: row.get(2)?,
        size: row.get(3)?,
        recorded_ms: row.get(4)?,
        video,
        favorite: row.get(10)?,
        modified_ms: row.get(11)?,
    })
}

fn fourcc(code: &str) -> [u8; 4] {
    let mut bytes = [b' '; 4];
    for (slot, byte) in bytes.iter_mut().zip(code.bytes()) {
        *slot = byte;
    }
    bytes
}
