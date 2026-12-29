mod audio;
mod channel_layout;
mod codec;
mod encoder;
mod icon;
mod log;
mod mp4;
mod mux;
mod packet;
mod player;
mod save;
mod shrink;
mod source;
mod thumbnail;
mod trim;

pub use audio::fill_gaps;

pub use encoder::{
    EncodeError, EncoderSettings, VideoCodec, VideoEncoder, VideoFormat, open_encoder,
};
pub use icon::save_icon;
pub use log::quiet_ffmpeg_logs;
pub use mux::{MuxError, write_mp4};
pub use player::{Player, PlayerError, SoundTrack, Status, VideoFrame};
pub use save::{SAVER_THREAD, SaveDone, SaveError, SaveRequest, Saved, Saver, save_now};
pub use shrink::{ShrinkError, ShrinkSettings, is_shrunk, shrink, verify};
pub use thumbnail::{PictureError, make_thumbnails};
pub use trim::{TrimError, trim};
