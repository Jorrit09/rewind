use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::PictureError;
use super::colors::Colors;

const BLACK_LUMA: u8 = 0;
const NEUTRAL_CHROMA: u8 = 128;

/// The format and size of the source, the width of the tile and whether the range is full.
type Shape = (i32, i32, i32, i32, bool);

/// One picture made of `count` equal tiles side by side, in the format JPEG stores.
pub(super) struct Canvas {
    frame: AVFrame,
    tile_width: i32,
    tile_height: i32,
    tiles: u32,
    scaler: Option<(Shape, SwsContext)>,
    drawn: bool,
}

impl Canvas {
    pub fn new(tile_width: u32, tile_height: u32, count: u32) -> Result<Self, PictureError> {
        let tile_width = i32::try_from(tile_width).map_err(|_| PictureError::Missing("size"))?;
        let tile_height = i32::try_from(tile_height).map_err(|_| PictureError::Missing("size"))?;
        let tiles = i32::try_from(count).map_err(|_| PictureError::Missing("size"))?;
        let mut frame = AVFrame::new();
        frame.set_format(ffi::AV_PIX_FMT_YUV420P);
        frame.set_width(tile_width * tiles);
        frame.set_height(tile_height);
        frame.alloc_buffer()?;
        unsafe { (*frame.as_mut_ptr()).color_range = ffi::AVCOL_RANGE_JPEG };
        fill(&mut frame);
        Ok(Self {
            frame,
            tile_width,
            tile_height,
            tiles: count,
            scaler: None,
            drawn: false,
        })
    }

    pub fn drawn(&self) -> bool {
        self.drawn
    }

    pub fn frame(&self) -> &AVFrame {
        &self.frame
    }

    /// Scales the middle of `source` that has this canvas's tile shape into tile `slot`,
    /// turned `quarter_turns` times clockwise.
    pub fn draw(
        &mut self,
        source: &AVFrame,
        slot: u32,
        quarter_turns: u8,
    ) -> Result<(), PictureError> {
        if slot >= self.tiles {
            return Err(PictureError::Missing("tile"));
        }
        if source.width < 2 || source.height < 2 {
            return Err(PictureError::NoVideo);
        }
        let (tile_width, tile_height) = if quarter_turns.is_multiple_of(2) {
            (self.tile_width, self.tile_height)
        } else {
            (self.tile_height, self.tile_width)
        };
        let (x, y, width, height) = crop(source.width, source.height, tile_width, tile_height);
        let full_range = source.color_range == ffi::AVCOL_RANGE_JPEG;
        let shape = (source.format, width, height, tile_width, full_range);
        if self.scaler.as_ref().is_none_or(|(old, _)| *old != shape) {
            let scaler = SwsContext::get_context(
                width,
                height,
                source.format,
                tile_width,
                tile_height,
                ffi::AV_PIX_FMT_YUV420P,
                ffi::SWS_BICUBIC,
                None,
                None,
                None,
            )
            .ok_or(PictureError::Missing("pixel format conversion"))?;
            to_full_range(&scaler, full_range);
            self.scaler = Some((shape, scaler));
        }
        let Some((_, scaler)) = self.scaler.as_mut() else {
            return Err(PictureError::Missing("pixel format conversion"));
        };
        let source_planes = planes_at(source, x, y)?;
        let tile = i32::try_from(slot).map_err(|_| PictureError::Missing("tile"))?;
        let left = tile * self.tile_width;
        let colors = Colors::of(source);
        let mut upright: Option<AVFrame> = None;
        let (target_planes, target_lines) = if quarter_turns == 0 && colors.suit_jpeg() {
            (planes_at(&self.frame, left, 0)?, self.frame.linesize)
        } else {
            let mut frame = AVFrame::new();
            frame.set_format(ffi::AV_PIX_FMT_YUV420P);
            frame.set_width(tile_width);
            frame.set_height(tile_height);
            frame.alloc_buffer()?;
            let frame = upright.insert(frame);
            (planes_at(frame, 0, 0)?, frame.linesize)
        };
        unsafe {
            scaler.scale(
                source_planes.as_ptr().cast(),
                source.linesize.as_ptr(),
                0,
                height,
                target_planes.as_ptr(),
                target_lines.as_ptr(),
            )?;
        }
        if let Some(tile) = &mut upright {
            if !colors.suit_jpeg() {
                colors.to_jpeg(tile);
            }
            self.turn(tile, left, quarter_turns)?;
        }
        self.drawn = true;
        Ok(())
    }

    /// Copies `from` into the tile that starts at `left`, turned clockwise.
    fn turn(&self, from: &AVFrame, left: i32, quarter_turns: u8) -> Result<(), PictureError> {
        let targets = planes_at(&self.frame, left, 0)?;
        for (plane, half) in [(0, 0), (1, 1), (2, 1)] {
            let size = (from.width >> half, from.height >> half);
            for y in 0..self.tile_height >> half {
                for x in 0..self.tile_width >> half {
                    let (from_x, from_y) = before_turning((x, y), size, quarter_turns);
                    let read = from_y as isize * from.linesize[plane] as isize + from_x as isize;
                    let write = y as isize * self.frame.linesize[plane] as isize + x as isize;
                    unsafe { *targets[plane].offset(write) = *from.data[plane].offset(read) };
                }
            }
        }
        Ok(())
    }
}

/// Where in a picture of `width` x `height` the pixel at (`x`, `y`) of the turned picture is.
fn before_turning(
    (x, y): (i32, i32),
    (width, height): (i32, i32),
    quarter_turns: u8,
) -> (i32, i32) {
    match quarter_turns {
        1 => (y, height - 1 - x),
        2 => (width - 1 - x, height - 1 - y),
        3 => (width - 1 - y, x),
        _ => (x, y),
    }
}

/// JPEG stores the full 0-255 range, while video keeps to 16-235 unless it says otherwise.
fn to_full_range(scaler: &SwsContext, source_full: bool) {
    unsafe {
        let coefficients = ffi::sws_getCoefficients(ffi::SWS_CS_DEFAULT as i32);
        ffi::sws_setColorspaceDetails(
            scaler.as_ptr().cast_mut(),
            coefficients,
            i32::from(source_full),
            coefficients,
            1,
            0,
            1 << 16,
            1 << 16,
        );
    }
}

/// The largest centered area of a `width` x `height` picture with the shape of `shape_width` x `shape_height`.
fn crop(width: i32, height: i32, shape_width: i32, shape_height: i32) -> (i32, i32, i32, i32) {
    let even = |value: i64| i32::try_from(value & !1).unwrap_or(0);
    let (w, h) = (i64::from(width), i64::from(height));
    let (sw, sh) = (i64::from(shape_width), i64::from(shape_height));
    if w * sh > h * sw {
        let cropped = even(h * sw / sh).max(2);
        (even((w - i64::from(cropped)) / 2), 0, cropped, height)
    } else {
        let cropped = even(w * sh / sw).max(2);
        (0, even((h - i64::from(cropped)) / 2), width, cropped)
    }
}

/// Pointers to the pixel at (`x`, `y`) in every plane of `frame`.
fn planes_at(frame: &AVFrame, x: i32, y: i32) -> Result<[*mut u8; 4], PictureError> {
    let description = unsafe { ffi::av_pix_fmt_desc_get(frame.format).as_ref() }
        .ok_or(PictureError::Missing("pixel format"))?;
    let mut planes: [*mut u8; 4] = [std::ptr::null_mut(); 4];
    for component in &description.comp[..usize::from(description.nb_components)] {
        let plane = usize::try_from(component.plane).unwrap_or(0);
        if plane >= planes.len() || !planes[plane].is_null() {
            continue;
        }
        let chroma = component.plane != description.comp[0].plane;
        let (px, py) = if chroma {
            (
                x >> description.log2_chroma_w,
                y >> description.log2_chroma_h,
            )
        } else {
            (x, y)
        };
        let offset = isize::try_from(
            i64::from(py) * i64::from(frame.linesize[plane])
                + i64::from(px) * i64::from(component.step),
        )
        .map_err(|_| PictureError::Missing("pixel offset"))?;
        planes[plane] = unsafe { frame.data[plane].offset(offset) };
    }
    Ok(planes)
}

fn fill(frame: &mut AVFrame) {
    let height = usize::try_from(frame.height).unwrap_or(0);
    for (plane, value, rows) in [
        (0, BLACK_LUMA, height),
        (1, NEUTRAL_CHROMA, height.div_ceil(2)),
        (2, NEUTRAL_CHROMA, height.div_ceil(2)),
    ] {
        let stride = usize::try_from(frame.linesize[plane]).unwrap_or(0);
        unsafe { std::ptr::write_bytes(frame.data[plane], value, stride * rows) };
    }
}

#[cfg(test)]
mod tests {
    use super::{before_turning, crop};

    #[test]
    fn a_quarter_turn_clockwise_puts_the_bottom_left_at_the_top_left() {
        let size = (4, 2);
        assert_eq!(before_turning((0, 0), size, 1), (0, 1));
        assert_eq!(before_turning((1, 3), size, 1), (3, 0));
        assert_eq!(before_turning((0, 0), size, 2), (3, 1));
        assert_eq!(before_turning((0, 0), size, 3), (3, 0));
        assert_eq!(before_turning((1, 3), size, 3), (0, 1));
    }

    #[test]
    fn crops_to_the_middle_with_even_edges() {
        assert_eq!(crop(1920, 1080, 16, 9), (0, 0, 1920, 1080));
        assert_eq!(crop(3440, 1440, 16, 9), (440, 0, 2560, 1440));
        assert_eq!(crop(1080, 1920, 16, 9), (0, 656, 1080, 606));
        assert_eq!(crop(2, 2, 16, 9), (0, 0, 2, 2));
        assert_eq!(crop(1366, 768, 16, 9), (0, 0, 1364, 768));
    }
}
