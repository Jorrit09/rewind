use rsmpeg::avutil::AVFrame;
use rsmpeg::ffi;
use rsmpeg::swscale::SwsContext;

use super::ThumbnailError;

const BLACK_LUMA: u8 = 0;
const NEUTRAL_CHROMA: u8 = 128;

/// One picture made of `count` equal tiles side by side, in the format JPEG stores.
pub(super) struct Canvas {
    frame: AVFrame,
    tile_width: i32,
    tile_height: i32,
    tiles: u32,
    scaler: Option<((i32, i32, i32, bool), SwsContext)>,
    drawn: bool,
}

impl Canvas {
    pub fn new(tile_width: u32, tile_height: u32, count: u32) -> Result<Self, ThumbnailError> {
        let tile_width = i32::try_from(tile_width).map_err(|_| ThumbnailError::Missing("size"))?;
        let tile_height =
            i32::try_from(tile_height).map_err(|_| ThumbnailError::Missing("size"))?;
        let tiles = i32::try_from(count).map_err(|_| ThumbnailError::Missing("size"))?;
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

    /// Scales the middle of `source` that has this canvas's tile shape into tile `slot`.
    pub fn draw(&mut self, source: &AVFrame, slot: u32) -> Result<(), ThumbnailError> {
        if slot >= self.tiles {
            return Err(ThumbnailError::Missing("tile"));
        }
        if source.width < 2 || source.height < 2 {
            return Err(ThumbnailError::NoVideo);
        }
        let (x, y, width, height) = crop(
            source.width,
            source.height,
            self.tile_width,
            self.tile_height,
        );
        let full_range = source.color_range == ffi::AVCOL_RANGE_JPEG;
        let shape = (source.format, width, height, full_range);
        if self.scaler.as_ref().is_none_or(|(old, _)| *old != shape) {
            let scaler = SwsContext::get_context(
                width,
                height,
                source.format,
                self.tile_width,
                self.tile_height,
                ffi::AV_PIX_FMT_YUV420P,
                ffi::SWS_BICUBIC,
                None,
                None,
                None,
            )
            .ok_or(ThumbnailError::Missing("pixel format conversion"))?;
            to_full_range(&scaler, full_range);
            self.scaler = Some((shape, scaler));
        }
        let Some((_, scaler)) = self.scaler.as_mut() else {
            return Err(ThumbnailError::Missing("pixel format conversion"));
        };
        let source_planes = planes_at(source, x, y)?;
        let tile = i32::try_from(slot).map_err(|_| ThumbnailError::Missing("tile"))?;
        let target_planes = planes_at(&self.frame, tile * self.tile_width, 0)?;
        unsafe {
            scaler.scale(
                source_planes.as_ptr().cast(),
                source.linesize.as_ptr(),
                0,
                height,
                target_planes.as_ptr(),
                self.frame.linesize.as_ptr(),
            )?;
        }
        self.drawn = true;
        Ok(())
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
fn planes_at(frame: &AVFrame, x: i32, y: i32) -> Result<[*mut u8; 4], ThumbnailError> {
    let description = unsafe { ffi::av_pix_fmt_desc_get(frame.format).as_ref() }
        .ok_or(ThumbnailError::Missing("pixel format"))?;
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
        .map_err(|_| ThumbnailError::Missing("pixel offset"))?;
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
    use super::crop;

    #[test]
    fn crops_to_the_middle_with_even_edges() {
        assert_eq!(crop(1920, 1080, 16, 9), (0, 0, 1920, 1080));
        assert_eq!(crop(3440, 1440, 16, 9), (440, 0, 2560, 1440));
        assert_eq!(crop(1080, 1920, 16, 9), (0, 656, 1080, 606));
        assert_eq!(crop(2, 2, 16, 9), (0, 0, 2, 2));
        assert_eq!(crop(1366, 768, 16, 9), (0, 0, 1364, 768));
    }
}
