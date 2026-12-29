use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::rc::Rc;

use rewind_core::hdr::HdrCurve;
use rewind_core::platform::{ColorMatrix, GpuPicture};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
    D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
    DXGI_COLOR_SPACE_TYPE, DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709, DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020, DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_RATIONAL,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIKeyedMutex, IDXGIResource};
use windows::core::{Error, Interface, Result};

use super::VideoDevice;
use super::gl::{Gl, GlTexture, Loader, SharedDevice, SharedTexture};
use super::hdr::HdrColors;
use crate::capture::create_for_video;

const HANDOVER_MS: u32 = 1_000;
const FRAME_RATE: DXGI_RATIONAL = DXGI_RATIONAL {
    Numerator: 60,
    Denominator: 1,
};

/// Draws decoded pictures into an OpenGL texture, scaled on the graphics card. Lives on the
/// thread of the OpenGL context, which has to be current for every call and for the drop.
pub struct VideoScreen {
    decoder: ID3D11Device,
    /// Only for this thread, as OpenGL cannot share a device that decodes at the same time.
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    gl: Gl,
    shared: Option<Rc<SharedDevice>>,
    canvas: Option<Canvas>,
    hdr: Option<(HdrCurve, Option<HdrColors>)>,
}

/// Everything made for one size of picture and one size on screen.
struct Canvas {
    from: (u32, u32),
    to: (u32, u32),
    hdr: bool,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    view: ID3D11VideoProcessorOutputView,
    /// Where the decoder's device draws, and the same texture for the device of the screen.
    drawn: IDXGIKeyedMutex,
    received: IDXGIKeyedMutex,
    picture: ID3D11Texture2D,
    target: ID3D11Texture2D,
    link: Link,
}

enum Link {
    Shared(SharedTexture),
    /// For when OpenGL cannot read the texture itself.
    Copied {
        staging: ID3D11Texture2D,
        texture: GlTexture,
    },
}

impl VideoScreen {
    pub fn new(device: &VideoDevice, find: Loader) -> Result<Self> {
        let decoder = device.0.clone();
        let device = create_for_video(Some(&adapter_of(&decoder)?))?;
        let shared = SharedDevice::open(find, &device);
        tracing::info!(shared = shared.is_some(), "ready to show clips");
        let context = unsafe { device.GetImmediateContext() }?;
        Ok(Self {
            video: decoder.cast()?,
            video_context: unsafe { decoder.GetImmediateContext() }?.cast()?,
            decoder,
            gl: Gl::load(find).ok_or_else(Error::empty)?,
            context,
            device,
            shared,
            canvas: None,
            hdr: None,
        })
    }

    /// The colors for an HDR picture, or `None` to show it as a normal one.
    fn colors(&mut self, curve: Option<HdrCurve>) {
        let Some(curve) = curve else {
            self.hdr = None;
            return;
        };
        if self.hdr.as_ref().is_some_and(|(made, _)| *made == curve) {
            return;
        }
        let colors = HdrColors::new(&self.device, curve)
            .inspect_err(|error| tracing::warn!("cannot show HDR colors: {error}"))
            .ok();
        self.hdr = Some((curve, colors));
    }

    /// Draws `picture` at `width` x `height` and returns the texture it is in.
    ///
    /// # Safety
    ///
    /// The texture of `picture` must be valid and belong to the device of this screen.
    pub unsafe fn show(
        &mut self,
        picture: &GpuPicture,
        width: u32,
        height: u32,
    ) -> Result<NonZeroU32> {
        let from = (picture.width, picture.height);
        let to = (width.max(1), height.max(1));
        self.colors(picture.hdr);
        let hdr = matches!(self.hdr, Some((_, Some(_))));
        let canvas = match self.canvas.take() {
            Some(canvas) if canvas.from == from && canvas.to == to && canvas.hdr == hdr => canvas,
            _ => self.canvas(from, to, hdr)?,
        };
        let drawn = canvas.link.draw(&self.context, &canvas.target, to, || {
            self.blit(&canvas, picture)?;
            let _held = Held::take(&canvas.received)?;
            if let Some((_, Some(colors))) = &self.hdr {
                return colors.draw(
                    &self.device,
                    &self.context,
                    &canvas.picture,
                    &canvas.target,
                    to,
                );
            }
            unsafe { self.context.CopyResource(&canvas.target, &canvas.picture) };
            Ok(())
        });
        let texture = canvas.link.texture();
        self.canvas = Some(canvas);
        drawn.map(|()| texture)
    }

    /// Frees the texture, once nothing shows it any more.
    pub fn clear(&mut self) {
        self.canvas = None;
    }

    fn canvas(&mut self, from: (u32, u32), to: (u32, u32), hdr: bool) -> Result<Canvas> {
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: FRAME_RATE,
            InputWidth: from.0,
            InputHeight: from.1,
            OutputFrameRate: FRAME_RATE,
            OutputWidth: to.0,
            OutputHeight: to.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { self.video.CreateVideoProcessorEnumerator(&content) }?;
        let processor = unsafe { self.video.CreateVideoProcessor(&enumerator, 0) }?;
        let surface = texture(&self.decoder, to, Use::Handover { hdr })?;
        let handle = unsafe { surface.cast::<IDXGIResource>()?.GetSharedHandle() }?;
        let mut picture: Option<ID3D11Texture2D> = None;
        unsafe { self.device.OpenSharedResource(handle, &mut picture) }?;
        let picture = picture.ok_or_else(Error::empty)?;
        let target = texture(&self.device, to, Use::Drawn)?;
        let mut view = None;
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        unsafe {
            self.video.CreateVideoProcessorOutputView(
                &surface,
                &enumerator,
                &desc,
                Some(&mut view),
            )?;
        }
        Ok(Canvas {
            from,
            to,
            hdr,
            enumerator,
            processor,
            link: self.link(&target, to)?,
            drawn: surface.cast()?,
            received: picture.cast()?,
            picture,
            target,
            view: view.ok_or_else(Error::empty)?,
        })
    }

    fn link(&mut self, target: &ID3D11Texture2D, to: (u32, u32)) -> Result<Link> {
        if let Some(shared) = &self.shared {
            match SharedTexture::new(shared.clone(), self.gl, target) {
                Ok(texture) => return Ok(Link::Shared(texture)),
                Err(error) => {
                    tracing::info!("cannot share pictures with OpenGL, copying them: {error}");
                    self.shared = None;
                }
            }
        }
        let staging = texture(&self.device, to, Use::Read)?;
        let texture = GlTexture::new(self.gl)?;
        texture.allocate(to.0, to.1);
        Ok(Link::Copied { staging, texture })
    }

    fn blit(&self, canvas: &Canvas, picture: &GpuPicture) -> Result<()> {
        let source = unsafe { ID3D11Texture2D::from_raw_borrowed(&picture.texture) }
            .ok_or_else(Error::empty)?;
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: picture.slice,
                },
            },
        };
        let mut view = None;
        unsafe {
            self.video.CreateVideoProcessorInputView(
                source,
                &canvas.enumerator,
                &desc,
                Some(&mut view),
            )?;
        }
        let area = |(width, height): (u32, u32)| RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let (source_area, target_area) = (area(canvas.from), area(canvas.to));
        let context = &self.video_context;
        let processor = &canvas.processor;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(view),
            ..Default::default()
        };
        let _held = Held::take(&canvas.drawn)?;
        let drawn = unsafe {
            let source = if canvas.hdr {
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020
            } else {
                color_space(picture)
            };
            context.VideoProcessorSetStreamColorSpace1(processor, 0, source);
            context.VideoProcessorSetOutputColorSpace1(
                processor,
                // Both sides alike, so the card leaves the colors for the table to change.
                if canvas.hdr {
                    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                } else {
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
                },
            );
            context.VideoProcessorSetStreamSourceRect(
                processor,
                0,
                true,
                Some(&raw const source_area),
            );
            context.VideoProcessorSetStreamDestRect(
                processor,
                0,
                true,
                Some(&raw const target_area),
            );
            context.VideoProcessorSetStreamRotation(
                processor,
                0,
                picture.quarter_turns != 0,
                match picture.quarter_turns {
                    1 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                    2 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                    3 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                    _ => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
                },
            );
            // Otherwise drivers may "improve" the colors.
            context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
            context.VideoProcessorBlt(processor, &canvas.view, 0, std::slice::from_ref(&stream))
        };
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        drawn
    }
}

impl Link {
    fn texture(&self) -> NonZeroU32 {
        match self {
            Self::Shared(texture) => texture.id(),
            Self::Copied { texture, .. } => texture.id(),
        }
    }

    fn draw(
        &self,
        context: &ID3D11DeviceContext,
        target: &ID3D11Texture2D,
        (width, height): (u32, u32),
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Shared(texture) => texture.draw(draw),
            Self::Copied { staging, texture } => {
                draw()?;
                let mut mapped = Default::default();
                unsafe {
                    context.CopyResource(staging, target);
                    context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                    texture.write(width, height, mapped.pData, mapped.RowPitch);
                    context.Unmap(staging, 0);
                }
                Ok(())
            }
        }
    }
}

#[derive(PartialEq)]
enum Use {
    /// Goes from one device to the other. HDR needs finer steps between colors.
    Handover {
        hdr: bool,
    },
    Drawn,
    Read,
}

fn texture(
    device: &ID3D11Device,
    (width, height): (u32, u32),
    purpose: Use,
) -> Result<ID3D11Texture2D> {
    let read = purpose == Use::Read;
    let format: DXGI_FORMAT = match purpose {
        Use::Handover { hdr: true } => DXGI_FORMAT_R10G10B10A2_UNORM,
        _ => DXGI_FORMAT_B8G8R8A8_UNORM,
    };
    let drawn = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if read {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if read { 0 } else { drawn as u32 },
        CPUAccessFlags: if read {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: if matches!(purpose, Use::Handover { .. }) {
            D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32
        } else {
            0
        },
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }?;
    texture.ok_or_else(Error::empty)
}

fn adapter_of(device: &ID3D11Device) -> Result<IDXGIAdapter> {
    unsafe { device.cast::<IDXGIDevice>()?.GetAdapter() }
}

/// One device at a time has the texture that goes between them.
struct Held<'a>(&'a IDXGIKeyedMutex);

impl<'a> Held<'a> {
    fn take(mutex: &'a IDXGIKeyedMutex) -> Result<Self> {
        unsafe { mutex.AcquireSync(0, HANDOVER_MS) }?;
        Ok(Self(mutex))
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.ReleaseSync(0) };
    }
}

fn color_space(picture: &GpuPicture) -> DXGI_COLOR_SPACE_TYPE {
    match (picture.matrix, picture.full_range) {
        (ColorMatrix::Bt601, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
        (ColorMatrix::Bt601, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
        (ColorMatrix::Bt709, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        (ColorMatrix::Bt709, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
        (ColorMatrix::Bt2020, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020,
        (ColorMatrix::Bt2020, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
    }
}
