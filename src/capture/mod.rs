pub mod display;
mod bridge;
mod dxgi;
pub mod tone;
mod wgc;

use crate::encoder::Gpu;
use crate::error::{Error, Result};
use bridge::Bridge;
use display::{find_adapter_by_luid, find_display, luid_eq, DisplayInfo};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;

enum Way {
    Dup(dxgi::Duplication),
    Wgc(wgc::Wgc),
}

struct Live {
    way: Way,
    device: ID3D11Device,
    /// Only on laptops where the screen hangs on the other graphics chip.
    bridge: Option<Bridge>,
}

/// The image of one screen, as textures on the encoder's device.
///
/// A game that changes the resolution, a UAC prompt or a locked session take the image away for a while.
/// It is then reopened here, whatever size it comes back with; the caller only sees that nothing is new.
pub struct Screen {
    name: String,
    live: Option<Live>,
    use_wgc: bool,
    retry: Instant,
    pub w: u32,
    pub h: u32,
    pub turn: i32,
}

pub fn make_device(info: &DisplayInfo) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut d, mut c) = (None, None);
    unsafe {
        D3D11CreateDevice(
            &find_adapter_by_luid(info.adapter_luid)?,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut d),
            None,
            Some(&mut c),
        )?;
    }
    d.zip(c).ok_or_else(|| Error::Capture("no device".into()))
}

impl Screen {
    pub fn open(name: &str, gpu: &Gpu, pointer: bool) -> Result<Self> {
        let mut s = Self {
            name: name.to_string(),
            live: None,
            use_wgc: false,
            retry: Instant::now(),
            w: 0,
            h: 0,
            turn: 1,
        };
        if let Err(e) = s.reopen(gpu, pointer) {
            tracing::warn!("duplication: {e}; trying graphics capture");
            s.use_wgc = true;
            s.reopen(gpu, pointer).map_err(|e| Error::Capture(e.to_string()))?;
        }
        Ok(s)
    }

    fn reopen(&mut self, gpu: &Gpu, pointer: bool) -> Result<()> {
        self.live = None;
        let info = find_display(&self.name)?;
        let same = luid_eq(info.adapter_luid, gpu.luid);
        // On the same card the encoder reads the captured texture directly, without a second device.
        let (device, context) =
            if same { (gpu.device.clone(), gpu.context.clone()) } else { make_device(&info)? };
        let way = if self.use_wgc {
            Way::Wgc(wgc::Wgc::open(&info, &device, &context, pointer)?)
        } else {
            Way::Dup(dxgi::Duplication::open(&info, &device, &context)?)
        };
        let (w, h, turn) = match &way {
            Way::Dup(d) => (d.w, d.h, d.turn),
            Way::Wgc(g) => (g.w, g.h, 1),
        };
        let bridge = if same {
            None
        } else {
            Some(Bridge::new(&device, context, &gpu.device, gpu.context.clone(), w, h)?)
        };
        tracing::info!("screen {} {w}x{h} turn {turn} same card {same}", info.device_name);
        (self.w, self.h, self.turn) = (w, h, turn);
        self.live = Some(Live { way, device, bridge });
        Ok(())
    }

    pub fn grab(&mut self, gpu: &Gpu, pointer: bool, wait: u32) -> Result<Option<ID3D11Texture2D>> {
        let Some(l) = &mut self.live else {
            if Instant::now() >= self.retry {
                if let Err(e) = self.reopen(gpu, pointer) {
                    tracing::debug!("screen not back yet: {e}");
                    unsafe { gpu.device.GetDeviceRemovedReason()? };
                    self.retry = Instant::now() + Duration::from_millis(120);
                }
            }
            return Ok(None);
        };
        let got = match &mut l.way {
            Way::Dup(d) => d.grab(&l.device, pointer, wait),
            Way::Wgc(g) => g.grab(),
        };
        let got = got.and_then(|t| match (t, &mut l.bridge) {
            (Some(t), Some(b)) => b.carry(&t).map(Some),
            (t, _) => Ok(t),
        });
        match got {
            Ok(t) => Ok(t),
            Err(e) => {
                // Only a lost encoder card ends the session.
                unsafe { gpu.device.GetDeviceRemovedReason()? };
                tracing::info!("screen lost: {e}");
                self.live = None;
                self.retry = Instant::now() + Duration::from_millis(30);
                Ok(None)
            }
        }
    }
}

/// Reads a texture into rows of BGRA.
pub fn read_pixels(device: &ID3D11Device, context: &ID3D11DeviceContext, t: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        t.GetDesc(&mut d);
        let (w, h) = (d.Width, d.Height);
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.MiscFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut s = None;
        device.CreateTexture2D(&d, None, Some(&mut s))?;
        let s = s.ok_or_else(|| Error::Capture("no staging texture".into()))?;
        context.CopyResource(&s, t);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let row = w as usize * 4;
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            let p = (m.pData as *const u8).add(y * m.RowPitch as usize);
            out.extend_from_slice(std::slice::from_raw_parts(p, row));
        }
        context.Unmap(&s, 0);
        Ok((w, h, out))
    }
}
