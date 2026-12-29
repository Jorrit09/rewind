use std::ffi::c_void;

use rewind_core::hdr::{HdrCurve, to_sdr};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_SAMPLER_DESC,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE3D_DESC,
    D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_UNORM;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, HRESULT, Interface, PCSTR, Result, s, w};

const SHADER: &str = include_str!("hdr.hlsl");
/// Steps per color in the table. `hdr.hlsl` knows it too.
const STEPS: u32 = 48;

/// Shows HDR pictures in the colors of a normal screen, looked up in a table on the graphics card.
pub(super) struct HdrColors {
    corners: ID3D11VertexShader,
    colors: ID3D11PixelShader,
    smooth: ID3D11SamplerState,
    table: ID3D11ShaderResourceView,
}

impl HdrColors {
    pub fn new(device: &ID3D11Device, curve: HdrCurve) -> Result<Self> {
        let (mut corners, mut colors, mut smooth) = (None, None, None);
        let clamp = D3D11_TEXTURE_ADDRESS_CLAMP;
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: clamp,
            AddressV: clamp,
            AddressW: clamp,
            ..Default::default()
        };
        unsafe {
            let code = compile(s!("corners"), s!("vs_4_0"))?;
            device.CreateVertexShader(bytes(&code), None, Some(&mut corners))?;
            let code = compile(s!("colors"), s!("ps_4_0"))?;
            device.CreatePixelShader(bytes(&code), None, Some(&mut colors))?;
            device.CreateSamplerState(&sampler, Some(&mut smooth))?;
        }
        Ok(Self {
            corners: corners.ok_or_else(Error::empty)?,
            colors: colors.ok_or_else(Error::empty)?,
            smooth: smooth.ok_or_else(Error::empty)?,
            table: table(device, curve)?,
        })
    }

    /// Draws `picture` over `target`, which has the same size.
    pub fn draw(
        &self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        picture: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
        (width, height): (u32, u32),
    ) -> Result<()> {
        let (mut from, mut to) = (None, None);
        unsafe {
            device.CreateShaderResourceView(picture, None, Some(&mut from))?;
            device.CreateRenderTargetView(target, None, Some(&mut to))?;
            context.OMSetRenderTargets(Some(&[to]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.corners, None);
            context.PSSetShader(&self.colors, None);
            context.PSSetShaderResources(0, Some(&[from, Some(self.table.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            context.Draw(3, 0);
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(())
    }
}

fn table(device: &ID3D11Device, curve: HdrCurve) -> Result<ID3D11ShaderResourceView> {
    let step = |index: u32| index as f32 / (STEPS - 1) as f32;
    let mut colors = Vec::with_capacity((STEPS * STEPS * STEPS) as usize);
    for blue in 0..STEPS {
        for green in 0..STEPS {
            for red in 0..STEPS {
                let [r, g, b] = to_sdr(curve, [step(red), step(green), step(blue)])
                    .map(|part| (part * f32::from(u16::MAX)).round() as u16);
                colors.push([r, g, b, u16::MAX]);
            }
        }
    }
    let row = STEPS * size_of::<[u16; 4]>() as u32;
    let desc = D3D11_TEXTURE3D_DESC {
        Width: STEPS,
        Height: STEPS,
        Depth: STEPS,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16G16B16A16_UNORM,
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: colors.as_ptr().cast(),
        SysMemPitch: row,
        SysMemSlicePitch: row * STEPS,
    };
    let (mut texture, mut view) = (None, None);
    unsafe {
        device.CreateTexture3D(&desc, Some(&data), Some(&mut texture))?;
        let texture = texture.ok_or_else(Error::empty)?;
        device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
    }
    view.ok_or_else(Error::empty)
}

type Compile = unsafe extern "system" fn(
    *const c_void,
    usize,
    PCSTR,
    *const c_void,
    *const c_void,
    PCSTR,
    PCSTR,
    u32,
    u32,
    *mut *mut c_void,
    *mut *mut c_void,
) -> HRESULT;

/// The compiler is part of Windows and only loaded for the first HDR clip.
fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let library = w!("d3dcompiler_47.dll");
    let library = unsafe { LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    let compile =
        unsafe { GetProcAddress(library, s!("D3DCompile")) }.ok_or_else(Error::from_thread)?;
    let mut code = std::ptr::null_mut();
    let null = std::ptr::null();
    unsafe {
        let compile = std::mem::transmute::<unsafe extern "system" fn() -> isize, Compile>(compile);
        compile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            PCSTR::null(),
            null,
            null,
            entry,
            target,
            0,
            0,
            &mut code,
            std::ptr::null_mut(),
        )
        .ok()?;
        if code.is_null() {
            return Err(Error::empty());
        }
        Ok(ID3DBlob::from_raw(code))
    }
}

fn bytes(code: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(code.GetBufferPointer().cast(), code.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_compiles() {
        compile(s!("corners"), s!("vs_4_0")).unwrap();
        compile(s!("colors"), s!("ps_4_0")).unwrap();
        assert!(SHADER.contains(&format!("STEPS = {STEPS}.0")));
    }
}
