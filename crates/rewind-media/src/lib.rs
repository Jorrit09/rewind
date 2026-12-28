mod audio;
mod channel_layout;
mod encoder;
mod icon;
mod log;
mod mux;
mod open;
mod player;
mod save;
mod shrink;
mod thumbnail;

pub use audio::fill_gaps;

pub use encoder::{
    EncodeError, EncoderSettings, VideoCodec, VideoEncoder, VideoFormat, open_encoder,
};
pub use icon::save_icon;
pub use log::quiet_ffmpeg_logs;
pub use mux::{MuxError, write_mp4};
pub use player::{MAX_TRACKS, Player, PlayerError, Status, VideoFrame};
pub use save::{SAVER_THREAD, SaveDone, SaveError, SaveRequest, Saver, save_now};
pub use shrink::{ShrinkError, ShrinkSettings, is_shrunk, shrink, verify};
pub use thumbnail::{PictureError, make_thumbnails};
