use super::display::{find_adapter_by_luid, DisplayInfo};
use super::pointer::{Pointer, Reader};
use super::tone::{self, Tone};
use super::{Image, Take};
use crate::error::{Error, Result};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;

/// How long the copy is kept once the pointer is gone.
const KEEP: std::time::Duration = std::time::Duration::from_secs(3);

/// Desktop Duplication. The image is read where Windows keeps it. It comes without the mouse pointer;
/// that is told separately.
pub struct Duplication {
    dup: IDXGIOutputDuplication,
    /// Only on an HDR screen: the image in ordinary colours.
    tone: Option<(Tone, ID3D11Texture2D)>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The last image, only while the pointer is to be seen: when it moves over a still screen, Windows
    /// tells so, but without a picture. In a game that hides the pointer there is no copy.
    copy: Option<ID3D11Texture2D>,
    seen: std::time::Instant,
    origin: (i32, i32),
    reader: Reader,
    pointer: Option<Pointer>,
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
            let tone = if hdr {
                let white = tone::white(&info.device_name);
                tracing::info!("hdr screen, white at {white} nits");
                let plain = texture(device, w, h, 0)?;
                Some((Tone::new(device, context, &plain, white)?, plain))
            } else {
                None
            };
            Ok(Self {
                tone,
                device: device.clone(),
                context: context.clone(),
                copy: None,
                seen: std::time::Instant::now(),
                dup,
                origin: (info.x, info.y),
                reader: Reader::default(),
                pointer: None,
                filled: false,
                opened: std::time::Instant::now(),
                w,
                h,
                turn: d.Rotation.0,
            })
        }
    }

    /// Hands the newest image to `take`. False if nothing has changed since the last call.
    pub fn grab(&mut self, pointer: bool, wait: u32, take: Take) -> Result<bool> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        match unsafe { self.dup.AcquireNextFrame(wait, &mut info, &mut res) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(e) if e.code() == DXGI_ERROR_DEVICE_REMOVED || e.code() == DXGI_ERROR_DEVICE_RESET => return Err(e.into()),
            Err(_) => return Err(Error::Lost),
        }
        let r = self.pass(&info, res, pointer, take);
        // The image belongs to Windows again.
        let _ = unsafe { self.dup.ReleaseFrame() };
        r
    }

    fn pass(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO, res: Option<IDXGIResource>, pointer: bool, take: Take) -> Result<bool> {
        // A move of the pointer alone comes without a present time. So does the very first image if it is
        // asked for too early: it is black. A real one follows with the next refresh.
        let early = !self.filled && self.opened.elapsed().as_millis() < 1000;
        let new = info.LastPresentTime != 0 || (!self.filled && !early);
        let p = if pointer && self.turn <= 1 { self.reader.read(self.origin, self.w, self.h) } else { None };
        if !new && (!self.filled || p == self.pointer) {
            return Ok(false);
        }
        if p.is_some() {
            self.seen = std::time::Instant::now();
        } else if self.seen.elapsed() > KEEP {
            self.copy = None;
        }
        let image;
        let texture = if new {
            let Some(t) = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) else { return Ok(false) };
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut d) };
            if d.Width != self.w || d.Height != self.h {
                return Err(Error::Lost);
            }
            match &mut self.tone {
                Some((tone, plain)) if d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT => {
                    tone.draw(&t)?;
                    &*plain
                }
                _ => {
                    if p.is_some() && self.copy.is_none() {
                        self.copy = Some(texture(&self.device, self.w, self.h, 0)?);
                    }
                    if let Some(c) = &self.copy {
                        unsafe { self.context.CopyResource(c, &t) };
                    }
                    image = t;
                    &image
                }
            }
        } else {
            match (&self.copy, &self.tone) {
                (Some(c), _) | (None, Some((_, c))) => c,
                // The next change of the screen brings the pointer with it.
                _ => return Ok(false),
            }
        };
        (self.filled, self.pointer) = (true, p);
        take(&Image { texture, pointer: p, w: self.w, h: self.h, turn: self.turn })?;
        Ok(true)
    }
}
