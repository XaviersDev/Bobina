pub mod display;
mod bridge;
mod dxgi;
pub mod guard;
pub mod pointer;
pub mod tone;
mod wgc;

use crate::encoder::{Gpu, NVIDIA};
use crate::error::{Error, Result};
use bridge::Bridge;
pub use dxgi::texture;
use guard::Guard;
use display::{find_adapter_by_luid, find_display, luid_eq, DisplayInfo};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;

/// An image of the screen. It is only there during the call that hands it over.
pub struct Image<'a> {
    pub texture: &'a ID3D11Texture2D,
    /// Still to be drawn; None if there is none or it is in the picture already.
    pub pointer: Option<pointer::Pointer>,
    pub w: u32,
    pub h: u32,
    /// How the image is turned, as in DXGI_MODE_ROTATION.
    pub turn: i32,
}

pub type Take<'a> = &'a mut dyn FnMut(&Image) -> Result<()>;

enum Way {
    Dup(dxgi::Duplication),
    Wgc(wgc::Wgc),
}

struct Live {
    way: Way,
    /// Only on laptops where the screen hangs on the other graphics chip.
    bridge: Option<Bridge>,
    /// Whether everything on the screen went through the compositor when it was opened.
    through: bool,
}

/// The image of one screen, as textures on the encoder's device.
///
/// There are two ways to it. Graphics Capture gets by with one image in video memory where Desktop
/// Duplication holds three, but it knows neither HDR nor games that go past the desktop, and it is only
/// sure to give every second refresh of the screen.
///
/// Where everything is led through the compositor (see `guard`), only Graphics Capture will do: Desktop Duplication
/// then holds up the game, whose frame rate falls by half even if nothing is done with the images.
///
/// A game that changes the resolution, a UAC prompt or a locked session take the image away for a while.
/// It is then reopened here, whatever size it comes back with; the caller only sees that nothing is new.
pub struct Screen {
    name: String,
    live: Option<Live>,
    /// Images a second that are wanted; 0 if only one is.
    fps: u32,
    /// Graphics Capture did not work here.
    no_wgc: bool,
    /// Desktop Duplication did not.
    no_dup: bool,
    retry: Instant,
    guard: Guard,
    pub w: u32,
    pub h: u32,
    pub turn: i32,
}

/// A game has the screen to itself, past the desktop. Graphics Capture does not see such a one.
fn exclusive() -> bool {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Whether Graphics Capture shows all there is on a screen.
fn enough(info: &DisplayInfo, fps: u32) -> bool {
    // 119.88 Hz is told as 119.
    fps > 0 && info.hz + 1 >= fps * 2 && !exclusive() && !tone::hdr_screen(info)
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
    pub fn open(name: &str, gpu: &Gpu, pointer: bool, fps: u32) -> Result<Self> {
        let guard = Guard::new(fps);
        if fps > 0 && guard::needed() && !exclusive() {
            // The way is known, so it is not opened twice.
            for _ in 0..30 {
                if guard::THROUGH.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let mut s = Self {
            name: name.to_string(),
            live: None,
            fps,
            no_wgc: false,
            no_dup: false,
            retry: Instant::now(),
            guard,
            w: 0,
            h: 0,
            turn: 1,
        };
        if let Err(e) = s.reopen(gpu, pointer) {
            tracing::warn!("duplication: {e}; trying graphics capture");
            s.no_dup = true;
            s.reopen(gpu, pointer).map_err(|e| Error::Capture(e.to_string()))?;
        }
        Ok(s)
    }

    /// Only for measuring: Graphics Capture with so many images in store, or with 0 Desktop Duplication, and nobody
    /// who watches over it.
    pub fn forced(gpu: &Gpu, fps: u32, images: i32) -> Result<Self> {
        let info = find_display("")?;
        let way = if images > 0 {
            Way::Wgc(wgc::Wgc::open(&info, &gpu.device, &gpu.context, false, fps, images)?)
        } else {
            Way::Dup(dxgi::Duplication::open(&info, &gpu.device, &gpu.context)?)
        };
        let (w, h, turn) = match &way {
            Way::Dup(d) => (d.w, d.h, d.turn),
            Way::Wgc(g) => (g.w, g.h, 1),
        };
        Ok(Self { name: String::new(), live: Some(Live { way, bridge: None, through: guard::THROUGH.load(Ordering::Relaxed) }), fps, no_wgc: true, no_dup: false, retry: Instant::now(), guard: Guard::new(0), w, h, turn })
    }

    /// Whether Graphics Capture does as well here as Desktop Duplication, for less memory.
    fn light(&self, info: &DisplayInfo, gpu: &Gpu) -> bool {
        self.no_dup || !self.no_wgc && gpu.vendor == NVIDIA && luid_eq(info.adapter_luid, gpu.luid) && enough(info, self.fps)
    }

    fn reopen(&mut self, gpu: &Gpu, pointer: bool) -> Result<()> {
        self.live = None;
        let info = find_display(&self.name)?;
        let same = luid_eq(info.adapter_luid, gpu.luid);
        // On the same card the encoder reads the captured texture directly, without a second device.
        let (device, context) =
            if same { (gpu.device.clone(), gpu.context.clone()) } else { make_device(&info)? };
        let mut way = None;
        let through = guard::THROUGH.load(Ordering::Relaxed);
        if self.light(&info, gpu) || through && self.fps > 0 && !self.no_wgc {
            match wgc::Wgc::open(&info, &device, &context, pointer, self.fps, if through { wgc::POOL_THROUGH } else { wgc::POOL }) {
                Ok(g) => way = Some(Way::Wgc(g)),
                Err(e) if self.no_dup => return Err(e),
                Err(e) => {
                    tracing::warn!("graphics capture: {e}");
                    self.no_wgc = true;
                }
            }
        }
        let way = match way {
            Some(w) => w,
            None => Way::Dup(dxgi::Duplication::open(&info, &device, &context)?),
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
        let kind = match (&way, through) {
            (Way::Wgc(_), true) => "graphics capture through the compositor",
            (Way::Wgc(_), false) => "graphics capture",
            _ => "duplication",
        };
        tracing::info!("screen {} {w}x{h} turn {turn} same card {same}, {kind}", info.device_name);
        (self.w, self.h, self.turn) = (w, h, turn);
        *self.guard.0.light.lock().unwrap() = (matches!(way, Way::Wgc(_)) && !self.no_dup).then_some((info, through));
        self.live = Some(Live { way, bridge, through });
        Ok(())
    }

    /// Told of every frame of the video but the key frames: how large it came out.
    pub fn weighed(&self, bytes: usize) {
        let mut v = self.guard.0.sizes.lock().unwrap();
        if v.len() < 1000 {
            v.push(bytes as u32);
        }
    }

    /// Signalled when an image has come, if this can be told.
    pub fn arrived(&self) -> Option<HANDLE> {
        match &self.live {
            Some(Live { way: Way::Wgc(g), .. }) if g.single => Some(g.arrived()),
            _ => None,
        }
    }

    /// Hands the newest image to `take`. False if nothing is new.
    pub fn grab(&mut self, gpu: &Gpu, pointer: bool, wait: u32, take: Take) -> Result<bool> {
        let leave = self.guard.0.leave.swap(0, Ordering::Relaxed);
        if leave > 0 {
            tracing::info!("capture anew: {leave}");
            self.no_wgc |= leave == 2;
            self.live = None;
        }
        if self.live.as_ref().is_some_and(|l| l.through != guard::THROUGH.load(Ordering::Relaxed)) {
            self.live = None;
            self.retry = Instant::now();
        }
        let Some(l) = &mut self.live else {
            if Instant::now() >= self.retry {
                if let Err(e) = self.reopen(gpu, pointer) {
                    tracing::debug!("screen not back yet: {e}");
                    unsafe { gpu.device.GetDeviceRemovedReason()? };
                    self.retry = Instant::now() + Duration::from_millis(120);
                }
            }
            return Ok(false);
        };
        // What goes wrong with the taker is no fault of the screen.
        let mut fault = None;
        let bridge = &mut l.bridge;
        let mut pass = |i: &Image| {
            let carried;
            let i = match bridge {
                Some(b) => {
                    carried = b.carry(i.texture)?;
                    &Image { texture: &carried, ..*i }
                }
                None => i,
            };
            fault = take(i).err();
            Ok(())
        };
        let got = match &mut l.way {
            Way::Dup(d) => d.grab(pointer, wait, &mut pass),
            Way::Wgc(g) => g.grab(pointer, &mut pass),
        };
        if let Some(e) = fault {
            return Err(e);
        }
        got.or_else(|e| {
            // Only a lost encoder card ends the session.
            unsafe { gpu.device.GetDeviceRemovedReason()? };
            tracing::info!("screen lost: {e}");
            self.live = None;
            self.retry = Instant::now() + Duration::from_millis(30);
            Ok(false)
        })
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
