use super::display::{find_adapter_by_luid, DisplayInfo};
use super::tone::{self, Tone};
use crate::error::{Error, Result};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, HICON, ICONINFO,
};

#[derive(Clone, Copy, PartialEq, Default)]
struct Pointer {
    shown: bool,
    x: i32,
    y: i32,
    shape: isize,
}

/// Desktop Duplication. It leaves the mouse pointer out of the image, so the pointer is drawn on a copy.
pub struct Duplication {
    context: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    clean: ID3D11Texture2D,
    /// Only on an HDR screen.
    tone: Option<Tone>,
    with_pointer: Option<ID3D11Texture2D>,
    origin: (i32, i32),
    pointer: Pointer,
    hotspot: (isize, i32, i32),
    filled: bool,
    opened: std::time::Instant,
    pub w: u32,
    pub h: u32,
    pub turn: i32,
}

pub fn texture(device: &ID3D11Device, w: u32, h: u32, misc: u32) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: misc,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t))? };
    t.ok_or_else(|| Error::Capture("no texture".into()))
}

impl Duplication {
    pub fn open(info: &DisplayInfo, device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        unsafe {
            let output: IDXGIOutput1 = find_adapter_by_luid(info.adapter_luid)?.EnumOutputs(info.output_index)?.cast()?;
            // Asked the old way, Windows cuts an HDR image down to 8 bits by itself, and badly.
            let hdr = tone::is_hdr(&output)
                .then(|| output.cast::<IDXGIOutput5>()?.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM]))
                .and_then(|r| r.map_err(|e| tracing::warn!("hdr: {e}")).ok());
            let (dup, hdr) = match hdr {
                Some(d) => (d, true),
                None => (output.DuplicateOutput(device)?, false),
            };
            let d = dup.GetDesc();
            // The image arrives unturned: on a portrait screen its sides are swapped.
            let (w, h) = (d.ModeDesc.Width.max(1), d.ModeDesc.Height.max(1));
            let clean = texture(device, w, h, 0)?;
            let tone = if hdr {
                let white = tone::white(&info.device_name);
                tracing::info!("hdr screen, white at {white} nits");
                Some(Tone::new(device, context, &clean, white)?)
            } else {
                None
            };
            Ok(Self {
                context: context.clone(),
                clean,
                tone,
                with_pointer: None,
                dup,
                origin: (info.x, info.y),
                pointer: Pointer::default(),
                hotspot: (0, 0, 0),
                filled: false,
                opened: std::time::Instant::now(),
                w,
                h,
                turn: d.Rotation.0,
            })
        }
    }

    /// The newest image, or None if nothing has changed since the last call.
    pub fn grab(&mut self, device: &ID3D11Device, pointer: bool, wait: u32) -> Result<Option<ID3D11Texture2D>> {
        let fresh = self.pull(wait)?;
        if !self.filled {
            return Ok(None);
        }
        let p = if pointer && self.turn <= 1 { self.read_pointer() } else { Pointer::default() };
        let moved = p != self.pointer;
        self.pointer = p;
        if !fresh && !moved {
            return Ok(None);
        }
        if p.shown {
            match self.draw_pointer(device, p) {
                Ok(t) => return Ok(Some(t)),
                Err(e) => tracing::warn!("pointer: {e}"),
            }
        }
        Ok(Some(self.clean.clone()))
    }

    fn pull(&mut self, wait: u32) -> Result<bool> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        unsafe {
            match self.dup.AcquireNextFrame(wait, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) if e.code() == DXGI_ERROR_DEVICE_REMOVED || e.code() == DXGI_ERROR_DEVICE_RESET => {
                    return Err(e.into())
                }
                Err(_) => return Err(Error::Lost),
            }
            // A move of the pointer alone comes without a present time. So does the very first image if it is
            // asked for too early: it is black. A real one follows with the next refresh.
            let early = !self.filled && self.opened.elapsed().as_millis() < 1000;
            let new = info.LastPresentTime != 0 || (!self.filled && !early);
            let mut same = true;
            if new {
                if let Some(t) = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    t.GetDesc(&mut d);
                    same = d.Width == self.w && d.Height == self.h;
                    if same {
                        match &mut self.tone {
                            Some(tone) if d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT => tone.draw(&t)?,
                            _ => self.context.CopyResource(&self.clean, &t),
                        }
                        self.filled = true;
                    }
                }
            }
            // Released at once: a held frame would stall the desktop.
            let _ = self.dup.ReleaseFrame();
            if !same {
                return Err(Error::Lost);
            }
            Ok(new && self.filled)
        }
    }

    fn read_pointer(&mut self) -> Pointer {
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe {
            if GetCursorInfo(&mut c).is_err() || c.flags.0 & CURSOR_SHOWING.0 == 0 || c.hCursor.is_invalid() {
                return Pointer::default();
            }
        }
        let (x, y) = (c.ptScreenPos.x - self.origin.0, c.ptScreenPos.y - self.origin.1);
        if x < -64 || y < -64 || x > self.w as i32 + 64 || y > self.h as i32 + 64 {
            return Pointer::default();
        }
        Pointer { shown: true, x, y, shape: c.hCursor.0 as isize }
    }

    fn draw_pointer(&mut self, device: &ID3D11Device, p: Pointer) -> Result<ID3D11Texture2D> {
        unsafe {
            if self.with_pointer.is_none() {
                self.with_pointer = Some(texture(device, self.w, self.h, D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32)?);
            }
            let t = self.with_pointer.clone().unwrap();
            let shape = HICON(p.shape as *mut _);
            if self.hotspot.0 != p.shape {
                let mut i = ICONINFO::default();
                GetIconInfo(shape, &mut i)?;
                let _ = DeleteObject(i.hbmMask);
                let _ = DeleteObject(i.hbmColor);
                self.hotspot = (p.shape, i.xHotspot as i32, i.yHotspot as i32);
            }
            self.context.CopyResource(&t, &self.clean);
            let s: IDXGISurface1 = t.cast()?;
            let dc = s.GetDC(false)?;
            let r = DrawIconEx(dc, p.x - self.hotspot.1, p.y - self.hotspot.2, shape, 0, 0, 0, None, DI_NORMAL);
            s.ReleaseDC(None)?;
            r?;
            Ok(t)
        }
    }
}
