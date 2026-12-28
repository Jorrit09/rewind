use std::ffi::{CStr, c_void};
use std::num::NonZeroU32;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::core::{BOOL, Error, Interface, Result};

const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE_BINDING_2D: u32 = 0x8069;
const TEXTURE_MAG_FILTER: u32 = 0x2800;
const TEXTURE_MIN_FILTER: u32 = 0x2801;
const TEXTURE_WRAP_S: u32 = 0x2802;
const TEXTURE_WRAP_T: u32 = 0x2803;
const LINEAR: i32 = 0x2601;
const CLAMP_TO_EDGE: i32 = 0x812F;
const RGBA8: i32 = 0x8058;
const BGRA: u32 = 0x80E1;
const UNSIGNED_BYTE: u32 = 0x1401;
const UNPACK_ROW_LENGTH: u32 = 0x0CF2;
const ACCESS_READ_ONLY: u32 = 0;

/// Finds an OpenGL function by its name.
pub type Loader<'a> = &'a dyn Fn(&CStr) -> *const c_void;

macro_rules! functions {
    ($name:ident { $($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        #[derive(Clone, Copy)]
        pub(super) struct $name {
            $($field: unsafe extern "system" fn($($arg),*) $(-> $ret)?,)*
        }

        impl $name {
            pub fn load(find: Loader) -> Option<Self> {
                Some(Self {
                    $($field: {
                        let found = find($symbol);
                        if found.is_null() {
                            return None;
                        }
                        // The driver promises this signature for this name.
                        unsafe {
                            std::mem::transmute::<
                                *const c_void,
                                unsafe extern "system" fn($($arg),*) $(-> $ret)?,
                            >(found)
                        }
                    },)*
                })
            }
        }
    };
}

functions!(Gl {
    gen_textures = c"glGenTextures": fn(i32, *mut u32);
    delete_textures = c"glDeleteTextures": fn(i32, *const u32);
    bind_texture = c"glBindTexture": fn(u32, u32);
    get_integer = c"glGetIntegerv": fn(u32, *mut i32);
    tex_parameter = c"glTexParameteri": fn(u32, u32, i32);
    tex_image = c"glTexImage2D": fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    tex_sub_image = c"glTexSubImage2D": fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    pixel_store = c"glPixelStorei": fn(u32, i32);
});

functions!(Dx {
    open_device = c"wglDXOpenDeviceNV": fn(*mut c_void) -> *mut c_void;
    close_device = c"wglDXCloseDeviceNV": fn(*mut c_void) -> BOOL;
    register = c"wglDXRegisterObjectNV":
        fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void;
    unregister = c"wglDXUnregisterObjectNV": fn(*mut c_void, *mut c_void) -> BOOL;
    lock = c"wglDXLockObjectsNV": fn(*mut c_void, i32, *mut *mut c_void) -> BOOL;
    unlock = c"wglDXUnlockObjectsNV": fn(*mut c_void, i32, *mut *mut c_void) -> BOOL;
});

/// An OpenGL texture. All of this needs the OpenGL context it was made in to be current.
pub(super) struct GlTexture {
    gl: Gl,
    id: NonZeroU32,
}

impl GlTexture {
    pub fn new(gl: Gl) -> Result<Self> {
        let mut id = 0;
        unsafe { (gl.gen_textures)(1, &mut id) };
        let id = NonZeroU32::new(id).ok_or_else(Error::empty)?;
        Ok(Self { gl, id })
    }

    pub fn id(&self) -> NonZeroU32 {
        self.id
    }

    /// Runs `act` with this texture bound, and binds what was there before again.
    fn bound(&self, act: impl FnOnce(&Gl)) {
        let mut before = 0;
        unsafe {
            (self.gl.get_integer)(TEXTURE_BINDING_2D, &mut before);
            (self.gl.bind_texture)(TEXTURE_2D, self.id.get());
            act(&self.gl);
            (self.gl.bind_texture)(TEXTURE_2D, before as u32);
        }
    }

    fn smooth(&self) {
        self.bound(|gl| unsafe {
            (gl.tex_parameter)(TEXTURE_2D, TEXTURE_MIN_FILTER, LINEAR);
            (gl.tex_parameter)(TEXTURE_2D, TEXTURE_MAG_FILTER, LINEAR);
            (gl.tex_parameter)(TEXTURE_2D, TEXTURE_WRAP_S, CLAMP_TO_EDGE);
            (gl.tex_parameter)(TEXTURE_2D, TEXTURE_WRAP_T, CLAMP_TO_EDGE);
        });
    }

    /// Makes room for a picture that is copied in with [`write`](Self::write).
    pub fn allocate(&self, width: u32, height: u32) {
        self.bound(|gl| unsafe {
            (gl.tex_image)(
                TEXTURE_2D,
                0,
                RGBA8,
                width as i32,
                height as i32,
                0,
                BGRA,
                UNSIGNED_BYTE,
                std::ptr::null(),
            );
        });
        self.smooth();
    }

    /// # Safety
    ///
    /// `pixels` must point to `height` rows of `row_bytes` bytes.
    pub unsafe fn write(&self, width: u32, height: u32, pixels: *const c_void, row_bytes: u32) {
        self.bound(|gl| unsafe {
            (gl.pixel_store)(UNPACK_ROW_LENGTH, (row_bytes / 4) as i32);
            (gl.tex_sub_image)(
                TEXTURE_2D,
                0,
                0,
                0,
                width as i32,
                height as i32,
                BGRA,
                UNSIGNED_BYTE,
                pixels,
            );
            (gl.pixel_store)(UNPACK_ROW_LENGTH, 0);
        });
    }
}

impl Drop for GlTexture {
    fn drop(&mut self) {
        unsafe { (self.gl.delete_textures)(1, &self.id.get()) };
    }
}

/// Lets OpenGL read Direct3D textures without copying them. The driver uses the device from
/// inside OpenGL without a lock, so nothing else may use it: not even the decoder.
pub(super) struct SharedDevice {
    dx: Dx,
    handle: *mut c_void,
}

impl SharedDevice {
    /// `None` when the driver cannot, or OpenGL runs on another graphics card.
    pub fn open(find: Loader, device: &ID3D11Device) -> Option<std::rc::Rc<Self>> {
        let dx = Dx::load(find)?;
        let handle = unsafe { (dx.open_device)(device.as_raw()) };
        (!handle.is_null()).then(|| std::rc::Rc::new(Self { dx, handle }))
    }
}

impl Drop for SharedDevice {
    fn drop(&mut self) {
        let _ = unsafe { (self.dx.close_device)(self.handle) };
    }
}

/// A Direct3D texture that OpenGL sees as its own, except while Direct3D draws in it.
pub(super) struct SharedTexture {
    device: std::rc::Rc<SharedDevice>,
    object: *mut c_void,
    texture: GlTexture,
}

impl SharedTexture {
    pub fn new(
        device: std::rc::Rc<SharedDevice>,
        gl: Gl,
        source: &ID3D11Texture2D,
    ) -> Result<Self> {
        let texture = GlTexture::new(gl)?;
        let object = unsafe {
            (device.dx.register)(
                device.handle,
                source.as_raw(),
                texture.id().get(),
                TEXTURE_2D,
                ACCESS_READ_ONLY,
            )
        };
        if object.is_null() {
            return Err(Error::from_thread());
        }
        let shared = Self {
            device,
            object,
            texture,
        };
        shared.lock()?;
        shared.texture.smooth();
        Ok(shared)
    }

    pub fn id(&self) -> NonZeroU32 {
        self.texture.id()
    }

    pub fn draw(&self, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        let mut object = self.object;
        unsafe { (self.device.dx.unlock)(self.device.handle, 1, &mut object) }.ok()?;
        let drawn = draw();
        self.lock()?;
        drawn
    }

    fn lock(&self) -> Result<()> {
        let mut object = self.object;
        unsafe { (self.device.dx.lock)(self.device.handle, 1, &mut object) }.ok()
    }
}

impl Drop for SharedTexture {
    fn drop(&mut self) {
        let mut object = self.object;
        unsafe {
            let _ = (self.device.dx.unlock)(self.device.handle, 1, &mut object);
            let _ = (self.device.dx.unregister)(self.device.handle, self.object);
        }
    }
}
