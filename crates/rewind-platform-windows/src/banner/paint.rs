use rewind_core::banner::{BannerKind, BannerMessage};
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2,
    D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Brush, ID2D1DCRenderTarget, ID2D1Factory, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::core::{PCWSTR, Result, w};
use windows_numerics::Vector2;

const FONT: PCWSTR = w!("Segoe UI Variable Text");
const LOCALE: PCWSTR = w!("en-us");
const TITLE_SIZE: f32 = 15.0;
const DETAIL_SIZE: f32 = 13.0;

const SHADOW: f32 = 16.0;
const SHADOW_LAYERS: u8 = 10;
const SHADOW_OFFSET: f32 = 6.0;
const RADIUS: f32 = 16.0;
const PAD_LEFT: f32 = 12.0;
const PAD_RIGHT: f32 = 20.0;
const PAD_Y: f32 = 12.0;
const BADGE: f32 = 40.0;
const GAP: f32 = 14.0;
const LINE_GAP: f32 = 1.0;
const MAX_TEXT: f32 = 300.0;
const GLYPH_BOX: f32 = 24.0;
const GLYPH_SCALE: f32 = BADGE * 0.66 / GLYPH_BOX;
const GLYPH_STROKE: f32 = 2.4;

const SURFACE: Color = Color(0x0E0F13, 0.86);
const SHADOW_COLOR: Color = Color(0x000000, 0.035);
const BORDER_TOP: Color = Color(0xFFFFFF, 0.22);
const BORDER_BOTTOM: Color = Color(0xFFFFFF, 0.05);
const TEXT_PRIMARY: Color = Color(0xF2F2F3, 1.0);
const TEXT_SECONDARY: Color = Color(0xA1A1AA, 1.0);
const SUCCESS: Color = Color(0x6FD3A0, 1.0);
const ERROR: Color = Color(0xF2777A, 1.0);
const ATTENTION: Color = Color(0xF2C46F, 1.0);
const BADGE_OPACITY: f32 = 0.18;

/// Distance from the screen edge to the card, in DIPs. The shadow may reach into it.
pub(super) const EDGE: f32 = 24.0;
pub(super) const SHADOW_MARGIN: f32 = SHADOW;

#[derive(Clone, Copy)]
struct Color(u32, f32);

impl Color {
    fn d2d(self) -> D2D1_COLOR_F {
        let channel = |shift: u32| ((self.0 >> shift) & 0xFF) as f32 / 255.0;
        D2D1_COLOR_F {
            r: channel(16),
            g: channel(8),
            b: channel(0),
            a: self.1,
        }
    }

    fn with_opacity(self, opacity: f32) -> Self {
        Self(self.0, self.1 * opacity)
    }
}

pub(super) struct Painter {
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    rounded: ID2D1StrokeStyle,
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    dc: HDC,
    surface: Option<Surface>,
}

struct Surface {
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    size: SIZE,
}

impl Painter {
    pub fn new() -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        let target = unsafe {
            d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            })
        }?;
        unsafe { target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        let rounded = unsafe {
            d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
        }?;
        let title = text_format(&dwrite, DWRITE_FONT_WEIGHT_SEMI_BOLD, TITLE_SIZE)?;
        let ellipsis = unsafe { dwrite.CreateEllipsisTrimmingSign(&title) }?;
        unsafe {
            title.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            title.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &ellipsis,
            )?;
        }
        let detail = text_format(&dwrite, DWRITE_FONT_WEIGHT_REGULAR, DETAIL_SIZE)?;
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self {
            dwrite,
            target,
            rounded,
            title,
            detail,
            dc,
            surface: None,
        })
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// Draws the banner and returns its size in pixels, shadow included.
    pub fn paint(&mut self, message: &BannerMessage, scale: f32) -> Result<SIZE> {
        let title = self.layout(&message.title, &self.title)?;
        let detail = self.layout(&message.detail, &self.detail)?;
        let (title_size, detail_size) = (metrics(&title)?, metrics(&detail)?);
        let text_width = title_size.0.max(detail_size.0).min(MAX_TEXT).ceil();
        let text_height = title_size.1 + LINE_GAP + detail_size.1;
        let card = Vector2 {
            X: PAD_LEFT + BADGE + GAP + text_width + PAD_RIGHT,
            Y: BADGE.max(text_height).ceil() + 2.0 * PAD_Y,
        };
        let pixels = |dips: f32| ((dips + 2.0 * SHADOW) * scale).ceil() as i32;
        let size = SIZE {
            cx: pixels(card.X),
            cy: pixels(card.Y),
        };
        self.bind(size, scale)?;

        let target = &self.target;
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F::default()));
        }
        let origin = Vector2 {
            X: SHADOW,
            Y: SHADOW,
        };
        self.shadow(origin, card)?;
        let card_shape = rounded(origin, card, RADIUS);
        let surface = self.brush(SURFACE)?;
        unsafe { target.FillRoundedRectangle(&card_shape, &surface) };
        self.border(origin, card)?;

        let accent = match message.kind {
            BannerKind::Saved => SUCCESS,
            BannerKind::Failed => ERROR,
            BannerKind::Setup => ATTENTION,
        };
        let center = Vector2 {
            X: origin.X + PAD_LEFT + BADGE / 2.0,
            Y: origin.Y + card.Y / 2.0,
        };
        let badge = self.brush(accent.with_opacity(BADGE_OPACITY))?;
        unsafe { target.FillEllipse(&circle(center, BADGE / 2.0), &badge) };
        self.glyph(message.kind, center, accent)?;

        let text_x = origin.X + PAD_LEFT + BADGE + GAP;
        let text_y = origin.Y + (card.Y - text_height) / 2.0;
        let primary = self.brush(TEXT_PRIMARY)?;
        let secondary = self.brush(TEXT_SECONDARY)?;
        unsafe {
            title.SetMaxWidth(text_width)?;
            detail.SetMaxWidth(text_width)?;
            target.DrawTextLayout(
                Vector2 {
                    X: text_x,
                    Y: text_y,
                },
                &title,
                &primary,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            target.DrawTextLayout(
                Vector2 {
                    X: text_x,
                    Y: text_y + title_size.1 + LINE_GAP,
                },
                &detail,
                &secondary,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            target.EndDraw(None, None)?;
        }
        Ok(size)
    }

    fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.dwrite
                .CreateTextLayout(&wide, format, MAX_TEXT, f32::MAX)
        }
    }

    fn bind(&mut self, size: SIZE, scale: f32) -> Result<()> {
        if self.surface.as_ref().is_none_or(|s| s.size != size) {
            self.release_surface();
            self.surface = Some(self.create_surface(size)?);
        }
        let rect = RECT {
            left: 0,
            top: 0,
            right: size.cx,
            bottom: size.cy,
        };
        unsafe {
            self.target.BindDC(self.dc, &rect)?;
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
        }
        Ok(())
    }

    fn create_surface(&self, size: SIZE) -> Result<Surface> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap =
            unsafe { CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }?;
        let previous = unsafe { SelectObject(self.dc, bitmap.into()) };
        Ok(Surface {
            bitmap,
            previous,
            size,
        })
    }

    fn release_surface(&mut self) {
        if let Some(surface) = self.surface.take() {
            unsafe {
                SelectObject(self.dc, surface.previous);
                let _ = DeleteObject(surface.bitmap.into());
            }
        }
    }

    fn brush(&self, color: Color) -> Result<ID2D1Brush> {
        let brush = unsafe { self.target.CreateSolidColorBrush(&color.d2d(), None) }?;
        Ok(brush.into())
    }

    fn shadow(&self, origin: Vector2, card: Vector2) -> Result<()> {
        let brush = self.brush(SHADOW_COLOR)?;
        for layer in 1..=SHADOW_LAYERS {
            let spread = SHADOW * f32::from(layer) / f32::from(SHADOW_LAYERS);
            let shape = rounded(
                Vector2 {
                    X: origin.X - spread * 0.6,
                    Y: origin.Y - spread * 0.6 + SHADOW_OFFSET * 0.5,
                },
                Vector2 {
                    X: card.X + spread * 1.2,
                    Y: card.Y + spread * 1.2,
                },
                RADIUS + spread * 0.6,
            );
            unsafe { self.target.FillRoundedRectangle(&shape, &brush) };
        }
        Ok(())
    }

    fn border(&self, origin: Vector2, card: Vector2) -> Result<()> {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: BORDER_TOP.d2d(),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: BORDER_BOTTOM.d2d(),
            },
        ];
        let brush = unsafe {
            let stops = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: origin,
                    endPoint: Vector2 {
                        X: origin.X,
                        Y: origin.Y + card.Y,
                    },
                },
                None,
                &stops,
            )?
        };
        let inset = rounded(
            Vector2 {
                X: origin.X + 0.5,
                Y: origin.Y + 0.5,
            },
            Vector2 {
                X: card.X - 1.0,
                Y: card.Y - 1.0,
            },
            RADIUS - 0.5,
        );
        unsafe {
            self.target
                .DrawRoundedRectangle(&inset, &brush, 1.0, None::<&ID2D1StrokeStyle>)
        };
        Ok(())
    }

    fn glyph(&self, kind: BannerKind, center: Vector2, color: Color) -> Result<()> {
        let brush = self.brush(color)?;
        let at = |x: f32, y: f32| Vector2 {
            X: center.X + (x - GLYPH_BOX / 2.0) * GLYPH_SCALE,
            Y: center.Y + (y - GLYPH_BOX / 2.0) * GLYPH_SCALE,
        };
        let stroke = GLYPH_STROKE * GLYPH_SCALE;
        unsafe {
            match kind {
                BannerKind::Saved => {
                    let corner = at(10.2, 15.7);
                    self.target
                        .DrawLine(at(7.0, 12.5), corner, &brush, stroke, &self.rounded);
                    self.target
                        .DrawLine(corner, at(17.0, 9.0), &brush, stroke, &self.rounded);
                }
                BannerKind::Failed | BannerKind::Setup => {
                    self.target.DrawLine(
                        at(12.0, 6.5),
                        at(12.0, 13.5),
                        &brush,
                        stroke,
                        &self.rounded,
                    );
                    self.target
                        .FillEllipse(&circle(at(12.0, 17.5), 1.4 * GLYPH_SCALE), &brush);
                }
            }
        }
        Ok(())
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.release_surface();
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

fn text_format(
    dwrite: &IDWriteFactory,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat> {
    unsafe {
        dwrite.CreateTextFormat(
            FONT,
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            LOCALE,
        )
    }
}

fn metrics(layout: &IDWriteTextLayout) -> Result<(f32, f32)> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe { layout.GetMetrics(&mut metrics) }?;
    Ok((metrics.widthIncludingTrailingWhitespace, metrics.height))
}

fn rounded(origin: Vector2, size: Vector2, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: origin.X,
            top: origin.Y,
            right: origin.X + size.X,
            bottom: origin.Y + size.Y,
        },
        radiusX: radius,
        radiusY: radius,
    }
}

fn circle(center: Vector2, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: center,
        radiusX: radius,
        radiusY: radius,
    }
}
