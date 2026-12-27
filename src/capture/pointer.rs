use super::Image;
use crate::error::Result;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface1;
use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, HICON, ICONINFO,
};

/// The mouse pointer over an image: its shape and the place of its upper left corner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pointer {
    shape: isize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Reads the pointer. Asks for the measures of a shape only when it changes.
#[derive(Default)]
pub struct Reader {
    shape: isize,
    hot: (i32, i32),
    size: (i32, i32),
}

impl Reader {
    /// The pointer on a screen that starts at `origin`, or None if it is hidden or elsewhere.
    pub fn read(&mut self, origin: (i32, i32), w: u32, h: u32) -> Option<Pointer> {
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe { GetCursorInfo(&mut c).ok()? };
        if c.flags.0 & CURSOR_SHOWING.0 == 0 || c.hCursor.is_invalid() {
            return None;
        }
        let shape = c.hCursor.0 as isize;
        if shape != self.shape {
            (self.hot, self.size) = measure(HICON(c.hCursor.0))?;
            self.shape = shape;
        }
        let (x, y) = (c.ptScreenPos.x - origin.0 - self.hot.0, c.ptScreenPos.y - origin.1 - self.hot.1);
        let ((pw, ph), (w, h)) = (self.size, (w as i32, h as i32));
        (x < w && y < h && x + pw > 0 && y + ph > 0).then_some(Pointer { shape, x, y, w: pw, h: ph })
    }
}

/// Hot spot and size of a shape.
fn measure(icon: HICON) -> Option<((i32, i32), (i32, i32))> {
    unsafe {
        let mut i = ICONINFO::default();
        GetIconInfo(icon, &mut i).ok()?;
        // Without a colour image the mask holds two pictures, one above the other.
        let plain = i.hbmColor.is_invalid();
        let mut b = BITMAP::default();
        let n = GetObjectW(if plain { i.hbmMask } else { i.hbmColor }, size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _));
        let _ = DeleteObject(i.hbmMask);
        let _ = DeleteObject(i.hbmColor);
        let h = if plain { b.bmHeight / 2 } else { b.bmHeight };
        (n > 0 && b.bmWidth > 0 && h > 0).then_some(((i.xHotspot as i32, i.yHotspot as i32), (b.bmWidth, h)))
    }
}

impl Pointer {
    /// Draws into a texture made for GDI that shows the screen from (`x`, `y`) on.
    pub fn draw(&self, t: &ID3D11Texture2D, x: i32, y: i32) -> Result<()> {
        unsafe {
            let s: IDXGISurface1 = t.cast()?;
            let dc = s.GetDC(false)?;
            let r = DrawIconEx(dc, self.x - x, self.y - y, HICON(self.shape as *mut _), 0, 0, 0, None, DI_NORMAL);
            s.ReleaseDC(None)?;
            Ok(r?)
        }
    }
}

/// A copy of the whole image with the pointer on it, in `store`.
pub fn baked(device: &ID3D11Device, context: &ID3D11DeviceContext, image: &Image, store: &mut Option<ID3D11Texture2D>) -> Result<ID3D11Texture2D> {
    let t = match store {
        Some(t) => t.clone(),
        None => store.insert(super::dxgi::texture(device, image.w, image.h, D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32)?).clone(),
    };
    unsafe { context.CopyResource(&t, image.texture) };
    if let Some(p) = &image.pointer {
        if let Err(e) = p.draw(&t, 0, 0) {
            tracing::warn!("pointer: {e}");
        }
    }
    Ok(t)
}
