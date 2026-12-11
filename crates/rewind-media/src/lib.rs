mod audio;
mod encoder;

pub use audio::fill_gaps;

pub use encoder::{
    EncodeError, EncoderSettings, VideoCodec, VideoEncoder, VideoFormat, open_encoder,
};
