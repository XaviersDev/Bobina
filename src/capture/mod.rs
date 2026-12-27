pub mod display;
mod bridge;
mod dxgi;
pub mod pointer;
pub mod tone;
mod wgc;

use crate::encoder::{Gpu, NVIDIA};
use crate::error::{Error, Result};
use crate::stats::Stats;
use bridge::Bridge;
pub use dxgi::texture;
use display::{find_adapter_by_luid, find_display, luid_eq, DisplayInfo};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};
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
}

/// Between a screen in use and the thread that watches it.
#[derive(Default)]
struct News {
    /// How many images came.
    images: AtomicU32,
    /// Graphics Capture has to go: 1 for now, 2 for good.
    leave: AtomicU32,
}

/// The image of one screen, as textures on the encoder's device.
///
/// There are two ways to it. Graphics Capture gets by with one image in video memory where Desktop
/// Duplication holds three, but it knows neither HDR nor games that go past the desktop, and it is only
/// sure to give every second refresh of the screen.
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
    news: Arc<News>,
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

/// Graphics Capture falls silent instead of failing, so it is watched from the side.
fn watch(was: DisplayInfo, fps: u32, news: Weak<News>) {
    std::thread::spawn(move || {
        let mut stats = None;
        let (mut images, mut short) = (0, 0);
        for n in 1u32.. {
            std::thread::sleep(Duration::from_millis(300));
            let Some(news) = news.upgrade() else { return };
            let same = |i: DisplayInfo| i.width == was.width && i.height == was.height && i.hmonitor == was.hmonitor && enough(&i, fps);
            if exclusive() || n % 10 == 0 && !find_display(&was.device_name).is_ok_and(same) {
                return news.leave.store(1, Ordering::Relaxed);
            }
            if n % 7 != 0 {
                continue;
            }
            // What the program in front draws has to arrive here, as far as the video wants it.
            let drawn = stats.get_or_insert_with(Stats::new).as_mut().and_then(|s| s.pace());
            let now = news.images.load(Ordering::Relaxed);
            let got = now.wrapping_sub(images) as f32 / 2.1;
            images = now;
            let lost = drawn.is_some_and(|d| got < d.min(fps as f32) * 0.85 - 2.0);
            short = if lost { short + 1 } else { 0 };
            if short >= 3 {
                tracing::info!("{got:.0} images a second of {drawn:?}");
                return news.leave.store(2, Ordering::Relaxed);
            }
        }
    });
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
        let mut s = Self {
            name: name.to_string(),
            live: None,
            fps,
            no_wgc: false,
            no_dup: false,
            retry: Instant::now(),
            news: Default::default(),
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
        if self.light(&info, gpu) {
            match wgc::Wgc::open(&info, &device, pointer, self.fps) {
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
        let kind = if matches!(way, Way::Wgc(_)) { "graphics capture" } else { "duplication" };
        tracing::info!("screen {} {w}x{h} turn {turn} same card {same}, {kind}", info.device_name);
        (self.w, self.h, self.turn) = (w, h, turn);
        // New for every opening: the watcher of the last one has nothing to say any more.
        self.news = Default::default();
        if matches!(way, Way::Wgc(_)) && !self.no_dup {
            watch(info, self.fps, Arc::downgrade(&self.news));
        }
        self.live = Some(Live { way, bridge });
        Ok(())
    }

    /// Signalled when an image has come, if this can be told.
    pub fn arrived(&self) -> Option<HANDLE> {
        match &self.live {
            Some(Live { way: Way::Wgc(g), .. }) => Some(g.arrived()),
            _ => None,
        }
    }

    /// Hands the newest image to `take`. False if nothing is new.
    pub fn grab(&mut self, gpu: &Gpu, pointer: bool, wait: u32, take: Take) -> Result<bool> {
        let leave = self.news.leave.swap(0, Ordering::Relaxed);
        if leave > 0 {
            tracing::info!("graphics capture ends: {leave}");
            self.no_wgc |= leave == 2;
            self.live = None;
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
        let (bridge, news) = (&mut l.bridge, &self.news);
        let mut pass = |i: &Image| {
            news.images.fetch_add(1, Ordering::Relaxed);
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
