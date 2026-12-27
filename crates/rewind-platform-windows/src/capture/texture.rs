use std::ffi::c_void;
use std::sync::Arc;

use rewind_core::platform::GpuSurface;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::{Interface, Result};

use super::device::create_for_encoder;

const POOL_SIZE: usize = 6;

#[derive(Debug, Clone)]
pub struct GpuFrame {
    texture: Arc<ID3D11Texture2D>,
    width: u32,
    height: u32,
}

impl GpuFrame {
    /// An empty frame on the card that records, to try its encoder without capturing.
    pub fn blank(width: u32, height: u32) -> Result<Self> {
        let desc = pool_desc(&D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ..Default::default()
        });
        Ok(Self {
            texture: Arc::new(create_texture(&create_for_encoder()?, &desc)?),
            width,
            height,
        })
    }

    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }
}

unsafe impl GpuSurface for GpuFrame {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn texture_handle(&self) -> *mut c_void {
        self.texture.as_raw()
    }

    fn device_handle(&self) -> *mut c_void {
        unsafe { self.texture.GetDevice() }.map_or(std::ptr::null_mut(), Interface::into_raw)
    }
}

pub(super) struct TexturePool {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    desc: D3D11_TEXTURE2D_DESC,
    textures: Vec<Arc<ID3D11Texture2D>>,
}

impl TexturePool {
    pub fn new(device: ID3D11Device, context: ID3D11DeviceContext) -> Self {
        Self {
            device,
            context,
            desc: D3D11_TEXTURE2D_DESC::default(),
            textures: Vec::new(),
        }
    }

    pub fn copy(
        &mut self,
        source: &ID3D11Texture2D,
        source_desc: &D3D11_TEXTURE2D_DESC,
    ) -> Result<Option<GpuFrame>> {
        let desc = pool_desc(source_desc);
        if !same_shape(&desc, &self.desc) {
            self.textures.clear();
            self.desc = desc;
        }

        let Some(texture) = self.take_free()? else {
            return Ok(None);
        };
        unsafe { self.context.CopyResource(&*texture, source) };
        Ok(Some(GpuFrame {
            texture,
            width: desc.Width,
            height: desc.Height,
        }))
    }

    fn take_free(&mut self) -> Result<Option<Arc<ID3D11Texture2D>>> {
        if let Some(free) = self
            .textures
            .iter_mut()
            .position(|t| Arc::get_mut(t).is_some())
        {
            return Ok(Some(self.textures[free].clone()));
        }
        if self.textures.len() >= POOL_SIZE {
            return Ok(None);
        }
        let texture = Arc::new(create_texture(&self.device, &self.desc)?);
        self.textures.push(texture.clone());
        Ok(Some(texture))
    }
}

fn create_texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture))? };
    texture.ok_or_else(windows::core::Error::empty)
}

fn pool_desc(source: &D3D11_TEXTURE2D_DESC) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: source.Width,
        Height: source.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: source.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

fn same_shape(a: &D3D11_TEXTURE2D_DESC, b: &D3D11_TEXTURE2D_DESC) -> bool {
    a.Width == b.Width && a.Height == b.Height && a.Format == b.Format
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
    };

    use super::super::device::warp_device;
    use super::*;

    fn warp_pool() -> TexturePool {
        let device = warp_device();
        let context = unsafe { device.GetImmediateContext() }.unwrap();
        TexturePool::new(device, context)
    }

    fn source(
        pool: &TexturePool,
        width: u32,
        format: DXGI_FORMAT,
    ) -> (ID3D11Texture2D, D3D11_TEXTURE2D_DESC) {
        let desc = pool_desc(&D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: 64,
            Format: format,
            ..Default::default()
        });
        let mut texture = None;
        unsafe {
            pool.device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .unwrap()
        };
        (texture.unwrap(), desc)
    }

    #[test]
    fn reuses_textures_once_frames_are_dropped() {
        let mut pool = warp_pool();
        let (texture, desc) = source(&pool, 128, DXGI_FORMAT_B8G8R8A8_UNORM);

        let first = pool.copy(&texture, &desc).unwrap().unwrap();
        assert_eq!((first.width(), first.height()), (128, 64));
        let first_raw = first.texture().clone();
        drop(first);
        let again = pool.copy(&texture, &desc).unwrap().unwrap();
        assert_eq!(again.texture(), &first_raw);
        assert_eq!(pool.textures.len(), 1);
    }

    #[test]
    fn drops_frames_when_every_texture_is_held() {
        let mut pool = warp_pool();
        let (texture, desc) = source(&pool, 128, DXGI_FORMAT_B8G8R8A8_UNORM);
        let held: Vec<_> = (0..POOL_SIZE)
            .map(|_| pool.copy(&texture, &desc).unwrap().unwrap())
            .collect();
        assert!(pool.copy(&texture, &desc).unwrap().is_none());

        let clone = held[0].clone();
        drop(held);
        assert!(pool.copy(&texture, &desc).unwrap().is_some());
        drop(clone);
    }

    #[test]
    fn rebuilds_when_the_size_or_format_changes() {
        let mut pool = warp_pool();
        let (small, small_desc) = source(&pool, 128, DXGI_FORMAT_B8G8R8A8_UNORM);
        let (large, large_desc) = source(&pool, 256, DXGI_FORMAT_B8G8R8A8_UNORM);
        let (rgba, rgba_desc) = source(&pool, 256, DXGI_FORMAT_R8G8B8A8_UNORM);

        let old = pool.copy(&small, &small_desc).unwrap().unwrap();
        let new = pool.copy(&large, &large_desc).unwrap().unwrap();
        assert_eq!((old.width(), new.width()), (128, 256));
        assert_eq!(pool.textures.len(), 1);

        drop(new);
        assert!(pool.copy(&rgba, &rgba_desc).unwrap().is_some());
        assert_eq!(pool.desc.Format, DXGI_FORMAT_R8G8B8A8_UNORM);
    }
}
