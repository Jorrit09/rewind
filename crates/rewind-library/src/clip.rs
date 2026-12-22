use std::path::{Path, PathBuf};
use std::time::Duration;

use rewind_core::thumbnail::Thumbnails;

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    /// The game folder the clip is in, or `None` for a clip directly in the clips folder.
    pub game: Option<String>,
    pub name: String,
    pub size: u64,
    /// When the clip was saved, in milliseconds since the Unix epoch.
    pub recorded_ms: i64,
    pub modified_ms: i64,
    /// `None` when the file could not be read as an MP4.
    pub video: Option<VideoInfo>,
    pub favorite: bool,
}

impl Clip {
    pub fn thumbnails(&self, dir: &Path) -> Thumbnails {
        Thumbnails::new(dir, self.size, self.modified_ms)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub duration: Duration,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub codec: Codec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Codec {
    Av1,
    Hevc,
    H264,
    Other(String),
}

impl Codec {
    pub fn from_fourcc(fourcc: [u8; 4]) -> Self {
        match &fourcc {
            b"av01" => Self::Av1,
            b"hvc1" | b"hev1" => Self::Hevc,
            b"avc1" | b"avc3" => Self::H264,
            other => Self::Other(String::from_utf8_lossy(other).trim().to_owned()),
        }
    }

    pub fn fourcc(&self) -> &str {
        match self {
            Self::Av1 => "av01",
            Self::Hevc => "hvc1",
            Self::H264 => "avc1",
            Self::Other(code) => code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    All,
    Favorites,
    Game(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSummary {
    pub name: String,
    pub clips: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub clips: u64,
    pub favorites: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: usize,
    pub removed: usize,
    pub updated: usize,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added == 0 && self.removed == 0 && self.updated == 0
    }
}
