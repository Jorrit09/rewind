use rewind_core::hdr::{HdrCurve, to_sdr};
use rewind_core::platform::ColorMatrix;
use rsmpeg::avutil::AVFrame;

use crate::source;

/// How the colors of a video are stored, apart from its range.
#[derive(Clone, Copy)]
pub(super) struct Colors {
    matrix: ColorMatrix,
    curve: Option<HdrCurve>,
}

impl Colors {
    pub fn of(frame: &AVFrame) -> Self {
        Self {
            matrix: source::matrix(frame),
            curve: source::hdr_curve(frame),
        }
    }

    /// True when JPEG, which always takes colors for BT.601, shows them right as they are.
    pub fn suit_jpeg(self) -> bool {
        self.matrix == ColorMatrix::Bt601 && self.curve.is_none()
    }

    fn rgb(self, luma: f32, [blue, red]: [f32; 2]) -> [f32; 3] {
        let (red_part, blue_part) = match self.matrix {
            ColorMatrix::Bt601 => (0.299, 0.114),
            ColorMatrix::Bt709 => (0.2126, 0.0722),
            ColorMatrix::Bt2020 => (0.2627, 0.0593),
        };
        let r = luma + 2.0 * (1.0 - red_part) * red;
        let b = luma + 2.0 * (1.0 - blue_part) * blue;
        let g = (luma - red_part * r - blue_part * b) / (1.0 - red_part - blue_part);
        let rgb = [r, g, b].map(|part| part.clamp(0.0, 1.0));
        self.curve.map_or(rgb, |curve| to_sdr(curve, rgb))
    }

    /// Changes a full range YUV 4:2:0 picture to the colors of JPEG.
    pub fn to_jpeg(self, frame: &mut AVFrame) {
        let [luma, blue, red] = [0, 1, 2].map(|plane| frame.data[plane]);
        let [luma_line, blue_line, red_line] =
            [0, 1, 2].map(|plane| frame.linesize[plane] as isize);
        let (width, height) = (frame.width as isize, frame.height as isize);
        for y in (0..height).step_by(2) {
            for x in (0..width).step_by(2) {
                let blue = unsafe { blue.offset(y / 2 * blue_line + x / 2) };
                let red = unsafe { red.offset(y / 2 * red_line + x / 2) };
                let chroma = unsafe { [*blue, *red] }.map(|part| (f32::from(part) - 128.0) / 255.0);
                let mut sum = [0.0; 2];
                let mut count = 0.0;
                for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
                    if x >= width || y >= height {
                        continue;
                    }
                    let luma = unsafe { &mut *luma.offset(y * luma_line + x) };
                    let [r, g, b] = self.rgb(f32::from(*luma) / 255.0, chroma);
                    let bright = 0.299 * r + 0.587 * g + 0.114 * b;
                    *luma = (bright * 255.0).round() as u8;
                    sum[0] += (b - bright) / 1.772;
                    sum[1] += (r - bright) / 1.402;
                    count += 1.0;
                }
                let [b, r] = sum.map(|part| (part / count * 255.0 + 128.0).round() as u8);
                unsafe { (*blue, *red) = (b, r) };
            }
        }
    }
}
