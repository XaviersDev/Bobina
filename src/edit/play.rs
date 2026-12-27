//! Shows a film with its sound while it is being cut.

use super::decode::{self, Decoder};
use super::render::{read, stage, Small};
use super::source::Source;
use crate::encoder::{open_gpu, Gpu};
use crate::error::{Error, Result};
use std::cell::Cell;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tiny_skia::Pixmap;
use windows::core::{implement, Interface, BSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, S_OK, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[implement(IMFMediaEngineNotify)]
struct Ear {
    hwnd: isize,
    msg: u32,
    fault: Arc<AtomicI32>,
}

impl IMFMediaEngineNotify_Impl for Ear_Impl {
    fn EventNotify(&self, event: u32, _: usize, code: u32) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.fault.store(if code == 0 { -1 } else { code as i32 }, Ordering::Relaxed);
        }
        if event != MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32 {
            unsafe {
                let _ = PostMessageW(HWND(self.hwnd as _), self.msg, WPARAM(event as usize), LPARAM(0));
            }
        }
        Ok(())
    }
}

pub fn card() -> Result<Gpu> {
    let screen = crate::capture::display::find_display("").map(|d| d.adapter_luid).unwrap_or_default();
    open_gpu("", screen)
}

pub struct Player {
    engine: IMFMediaEngine,
    context: ID3D11DeviceContext,
    target: ID3D11Texture2D,
    stage: ID3D11Texture2D,
    size: (u32, u32),
    /// Where to go once the engine has arrived where it was sent last.
    want: Cell<Option<f64>>,
    /// The picture of the last jump has not been seen yet.
    pub waits: Cell<bool>,
    /// Since when it is there without a new picture.
    idle: Cell<Option<Instant>>,
    fault: Arc<AtomicI32>,
    _manager: IMFDXGIDeviceManager,
}

impl Player {
    /// `size` is how large its pictures are. Whatever happens is told to the window by `msg`.
    pub fn new(gpu: &Gpu, path: &Path, size: (u32, u32), hwnd: HWND, msg: u32) -> Result<Self> {
        decode::start()?;
        unsafe {
            let none = || Error::Driver("no player".into());
            let _ = gpu.context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.ok_or_else(none)?;
            manager.ResetDevice(&gpu.device, token)?;
            let fault = Arc::new(AtomicI32::new(0));
            let ear: IMFMediaEngineNotify = Ear { hwnd: hwnd.0 as isize, msg, fault: fault.clone() }.into();
            let mut at = None;
            MFCreateAttributes(&mut at, 3)?;
            let at = at.ok_or_else(none)?;
            at.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &ear)?;
            at.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            at.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let f: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = f.CreateInstance(0, &at)?;
            engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(Self {
                engine,
                context: gpu.context.clone(),
                target: crate::capture::texture(&gpu.device, size.0, size.1, 0)?,
                stage: stage(&gpu.device, size)?,
                size,
                want: Cell::new(Some(0.0)),
                waits: Cell::new(true),
                idle: Cell::new(None),
                fault,
                _manager: manager,
            })
        }
    }

    /// The code of an error, if the film cannot be played.
    pub fn fault(&self) -> i32 {
        self.fault.load(Ordering::Relaxed)
    }

    fn ready(&self) -> bool {
        unsafe { self.engine.GetReadyState() >= MF_MEDIA_ENGINE_READY_HAVE_METADATA.0 as u16 }
    }

    /// Goes to a moment. Asked again and again, it leaves out what it has no time for.
    pub fn seek(&self, to: f64) {
        self.want.set(Some(to));
        self.waits.set(true);
        self.idle.set(None);
        self.go();
    }

    pub fn go(&self) {
        unsafe {
            if self.want.get().is_some() && self.ready() && !self.engine.IsSeeking().as_bool() {
                let _ = self.engine.SetCurrentTime(self.want.take().unwrap());
            }
        }
    }

    /// Whether it stands or runs where it was sent.
    pub fn there(&self) -> bool {
        self.want.get().is_none() && unsafe { !self.engine.IsSeeking().as_bool() }
    }

    pub fn play(&self, on: bool) {
        unsafe {
            let _ = if on { self.engine.Play() } else { self.engine.Pause() };
        }
    }

    pub fn now(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    /// The picture, if there is a new one.
    pub fn picture(&self) -> Option<Pixmap> {
        unsafe {
            let mut t = 0i64;
            let r = (Interface::vtable(&self.engine).OnVideoStreamTick)(self.engine.as_raw(), &mut t);
            if r != S_OK {
                // At the very end, or if it is sent where it already is, nothing new comes.
                if !self.waits.get() || !self.there() {
                    return None;
                }
                let since = self.idle.get().unwrap_or_else(Instant::now);
                self.idle.set(Some(since));
                if since.elapsed().as_millis() < 250 {
                    return None;
                }
                self.waits.set(false);
            }
            let all = RECT { left: 0, top: 0, right: self.size.0 as i32, bottom: self.size.1 as i32 };
            self.engine.TransferVideoFrame(&self.target, None, &all, None).ok()?;
            self.context.CopyResource(&self.stage, &self.target);
            let p = read(&self.context, &self.stage).ok()?;
            if self.there() {
                self.waits.set(false);
            }
            Some(p)
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

/// Small pictures of a film for the line below it, one after another. Ends early once `stop` is set.
pub fn stills(s: &Source, size: (u32, u32), stop: &AtomicBool, mut each: impl FnMut(usize, Pixmap)) -> Result<()> {
    let gpu = card()?;
    let mut d = Decoder::new(&gpu, s)?;
    let mut small = Small::new(&gpu, size)?;
    let mut f = File::open(&s.path)?;
    let keys: Vec<usize> = (0..s.frames()).filter(|n| s.video.samples[s.shown[*n] as usize].key).collect();
    // First a few over the whole length, then those in between.
    let step = keys.len().div_ceil(240).max(1);
    let list: Vec<usize> = keys.into_iter().step_by(step).collect();
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|n| std::cmp::Reverse(n.trailing_zeros().min(5)));
    for n in order {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let k = list[n];
        d.frames(s, &mut f, k..k + 1, &mut |_, t, sub| {
            each(k, small.shrink(t, sub, (s.w, s.h))?);
            Ok(())
        })?;
    }
    Ok(())
}
