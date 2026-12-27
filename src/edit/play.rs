//! Shows a film with its sound while it is being cut. All of it happens on a thread of its own: the window only says
//! what it wants and takes the pictures that are ready.

use super::decode::{self, Decoder};
use super::render::{read, stage, Small};
use super::source::Source;
use super::write::Place;
use crate::encoder::{open_gpu, Gpu};
use crate::error::{Error, Result};
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use windows::core::{implement, Interface, BSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, S_OK, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Where a film lies in the picture that is asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    /// How large the pictures are to be.
    pub size: (u32, u32),
    pub film: (u32, u32),
    pub place: Place,
}

enum Order {
    Show { n: u64, film: PathBuf, to: f64, play: bool, view: View },
    View(View),
    /// What will be shown next, so that it is there by then.
    Next(PathBuf, f64),
    /// Something has happened to a film.
    Wake,
    End,
}

#[implement(IMFMediaEngineNotify)]
struct Ear {
    tx: Sender<Order>,
    fault: Arc<AtomicI32>,
}

impl IMFMediaEngineNotify_Impl for Ear_Impl {
    fn EventNotify(&self, event: u32, _: usize, code: u32) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.fault.store(if code == 0 { -1 } else { code as i32 }, Ordering::Relaxed);
        }
        if event != MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32 {
            let _ = self.tx.send(Order::Wake);
        }
        Ok(())
    }
}

pub fn card() -> Result<Gpu> {
    let screen = crate::capture::display::find_display("").map(|d| d.adapter_luid).unwrap_or_default();
    open_gpu("", screen)
}

/// One film with its place in it.
struct Player {
    engine: IMFMediaEngine,
    film: PathBuf,
    to: f64,
    /// Where to go once the engine has arrived where it was sent last.
    want: Option<f64>,
    /// The picture of the last jump has not been seen yet.
    waits: bool,
    /// A picture came while it was still on its way.
    early: bool,
    /// Since when it is there without a new picture.
    idle: Option<Instant>,
    _manager: IMFDXGIDeviceManager,
}

impl Player {
    fn new(gpu: &Gpu, film: &Path, tx: &Sender<Order>, fault: &Arc<AtomicI32>) -> Result<Self> {
        unsafe {
            let none = || Error::Driver("no player".into());
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.ok_or_else(none)?;
            manager.ResetDevice(&gpu.device, token)?;
            let ear: IMFMediaEngineNotify = Ear { tx: tx.clone(), fault: fault.clone() }.into();
            let mut at = None;
            MFCreateAttributes(&mut at, 3)?;
            let at = at.ok_or_else(none)?;
            at.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &ear)?;
            at.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            at.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let f: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = f.CreateInstance(0, &at)?;
            engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            engine.SetSource(&BSTR::from(film.to_string_lossy().as_ref()))?;
            Ok(Self { engine, film: film.into(), to: 0.0, want: None, waits: true, early: false, idle: None, _manager: manager })
        }
    }

    /// Goes to a moment. Asked again and again, it leaves out what it has no time for.
    fn seek(&mut self, to: f64) {
        (self.to, self.want, self.waits, self.idle) = (to, Some(to), true, None);
        self.go();
    }

    fn go(&mut self) {
        unsafe {
            let ready = self.engine.GetReadyState() >= MF_MEDIA_ENGINE_READY_HAVE_METADATA.0 as u16;
            if self.want.is_some() && ready && !self.engine.IsSeeking().as_bool() {
                self.early = false;
                let _ = self.engine.SetCurrentTime(self.want.take().unwrap());
            }
        }
    }

    /// Whether it stands or runs where it was sent.
    fn there(&self) -> bool {
        self.want.is_none() && unsafe { !self.engine.IsSeeking().as_bool() }
    }

    fn play(&self, on: bool) {
        unsafe {
            let _ = if on { self.engine.Play() } else { self.engine.Pause() };
        }
    }

    /// Whether there is a picture that has not been shown yet.
    fn fresh(&mut self) -> bool {
        let mut t = 0i64;
        if unsafe { (Interface::vtable(&self.engine).OnVideoStreamTick)(self.engine.as_raw(), &mut t) } != S_OK {
            if !self.waits || !self.there() {
                return false;
            }
            // Mostly the picture was there before the engine said that it had arrived. If none came at all, as at the
            // very end or if it is sent where it already is, the one it has is taken after a while.
            let long = if self.early { 0 } else { 120 };
            if self.idle.get_or_insert_with(Instant::now).elapsed().as_millis() < long {
                return false;
            }
        } else if !self.there() {
            self.early = true;
        }
        if self.there() {
            self.waits = false;
        }
        true
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

/// What the pictures are drawn into.
struct Paper {
    size: (u32, u32),
    target: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    stage: ID3D11Texture2D,
}

impl Paper {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let target = crate::capture::texture(&gpu.device, size.0, size.1, 0)?;
        let mut view = None;
        unsafe { gpu.device.CreateRenderTargetView(&target, None, Some(&mut view))? };
        let view = view.ok_or_else(|| Error::Driver("no view".into()))?;
        Ok(Self { size, target, view, stage: stage(&gpu.device, size)? })
    }

    fn draw(&self, gpu: &Gpu, p: &Player, v: &View) -> Result<Pixmap> {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let [x, y, fw, fh] = v.place.rect(v.film, (w, h));
        let (x0, y0, x1, y1) = (x.max(0.0).round(), y.max(0.0).round(), (x + fw).min(w).round(), (y + fh).min(h).round());
        unsafe {
            gpu.context.ClearRenderTargetView(&self.view, &[0.0, 0.0, 0.0, 1.0]);
            if x1 - x0 >= 1.0 && y1 - y0 >= 1.0 {
                let part = |v: f32| v.clamp(0.0, 1.0);
                let from = MFVideoNormalizedRect { left: part((x0 - x) / fw), top: part((y0 - y) / fh), right: part((x1 - x) / fw), bottom: part((y1 - y) / fh) };
                let to = RECT { left: x0 as i32, top: y0 as i32, right: x1 as i32, bottom: y1 as i32 };
                p.engine.TransferVideoFrame(&self.target, Some(&from), &to, None)?;
            }
            gpu.context.CopyResource(&self.stage, &self.target);
        }
        read(&gpu.context, &self.stage)
    }
}

#[derive(Default)]
struct Shared {
    now: AtomicU64,
    /// The last jump whose picture has come.
    seen: AtomicU64,
    fault: Arc<AtomicI32>,
    picture: Mutex<Option<Pixmap>>,
}

/// The window's side of it.
pub struct Screen {
    tx: Sender<Order>,
    shared: Arc<Shared>,
    n: u64,
}

impl Screen {
    /// The window is told by `msg` when there is something to be taken.
    pub fn new(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared::default());
        let (t, s, h) = (tx.clone(), shared.clone(), hwnd.0 as isize);
        std::thread::spawn(move || {
            let tell = || unsafe {
                let _ = PostMessageW(HWND(h as _), msg, WPARAM(0), LPARAM(0));
            };
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = run(rx, t, &s, &tell) {
                tracing::error!("player: {e}");
                s.fault.store(-1, Ordering::Relaxed);
                tell();
            }
        });
        Self { tx, shared, n: 0 }
    }

    pub fn show(&mut self, film: &Path, to: f64, play: bool, view: View) {
        self.n += 1;
        let _ = self.tx.send(Order::Show { n: self.n, film: film.into(), to, play, view });
    }

    pub fn view(&self, v: View) {
        let _ = self.tx.send(Order::View(v));
    }

    pub fn next(&self, film: &Path, to: f64) {
        let _ = self.tx.send(Order::Next(film.into(), to));
    }

    /// Whether what was asked for last is what is seen.
    pub fn there(&self) -> bool {
        self.shared.seen.load(Ordering::Acquire) >= self.n
    }

    pub fn now(&self) -> f64 {
        f64::from_bits(self.shared.now.load(Ordering::Relaxed))
    }

    pub fn picture(&self) -> Option<Pixmap> {
        self.shared.picture.lock().ok()?.take()
    }

    /// The code of an error, if the film cannot be played.
    pub fn fault(&self) -> i32 {
        self.shared.fault.load(Ordering::Relaxed)
    }

    /// Becomes true with the first picture.
    pub fn begun(&self) -> impl Fn() -> bool + Send + 'static {
        let s = self.shared.clone();
        move || s.seen.load(Ordering::Relaxed) > 0 || s.fault.load(Ordering::Relaxed) != 0
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // The players hold the channel too, so it has to be said.
        let _ = self.tx.send(Order::End);
    }
}

fn run(rx: Receiver<Order>, tx: Sender<Order>, shared: &Shared, tell: &dyn Fn()) -> Result<()> {
    decode::start()?;
    let gpu = card()?;
    unsafe {
        let _ = gpu.context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
    }
    // Two of them: one is seen, the other one is already where it goes on.
    let mut all: Vec<Player> = Vec::new();
    let mut paper: Option<Paper> = None;
    let mut view: Option<View> = None;
    let (mut cur, mut asked, mut playing) = (usize::MAX, 0, false);
    loop {
        let quick = playing || all.iter().any(|p| p.waits);
        let first = match rx.recv_timeout(if quick { Duration::from_millis(3) } else { Duration::from_millis(500) }) {
            Ok(o) => Some(o),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let mut again = false;
        // Of many jumps only the last one counts.
        let mut jump = None;
        for o in first.into_iter().chain(rx.try_iter()) {
            match o {
                Order::Show { .. } => jump = Some(o),
                Order::View(v) => match &mut jump {
                    Some(Order::Show { view, .. }) => *view = v,
                    _ => (view, again) = (Some(v), true),
                },
                Order::Next(film, to) => {
                    let n = place(&mut all, cur, &film, |f| Player::new(&gpu, f, &tx, &shared.fault))?;
                    all[n].play(false);
                    if all[n].to != to || all[n].film != film {
                        all[n].seek(to);
                    }
                }
                Order::Wake => {}
                Order::End => return Ok(()),
            }
        }
        if let Some(Order::Show { n, film, to, play, view: v }) = jump {
            // The one that waits there already, or the one with this film.
            let ready = (0..all.len()).find(|i| *i != cur && all[*i].film == film && all[*i].to == to && !all[*i].waits);
            let i = match ready {
                Some(i) => i,
                None if all.get(cur).is_some_and(|p| p.film == film) => cur,
                None => place(&mut all, cur, &film, |f| Player::new(&gpu, f, &tx, &shared.fault))?,
            };
            if i != cur {
                if let Some(p) = all.get(cur) {
                    p.play(false);
                }
                cur = i;
            }
            if ready.is_some() {
                again = true;
                // It is not there any more once it has run.
                all[i].to = -1.0;
            } else {
                all[i].seek(to);
            }
            (asked, playing, view) = (n, play, Some(v));
            all[i].play(play);
        }
        for (i, p) in all.iter_mut().enumerate() {
            p.go();
            let fresh = p.fresh();
            if i != cur {
                continue;
            }
            shared.now.store(unsafe { p.engine.GetCurrentTime() }.to_bits(), Ordering::Relaxed);
            let Some(v) = view.filter(|_| fresh || again) else { continue };
            if paper.as_ref().is_none_or(|s| s.size != v.size) {
                paper = Some(Paper::new(&gpu, v.size)?);
            }
            match paper.as_ref().unwrap().draw(&gpu, p, &v) {
                Ok(pic) => {
                    if let Ok(mut s) = shared.picture.lock() {
                        *s = Some(pic);
                    }
                    if !p.waits {
                        shared.seen.store(asked, Ordering::Release);
                    }
                    tell();
                }
                // Before the first picture there is nothing to be drawn.
                Err(e) => tracing::debug!("no picture: {e}"),
            }
        }
        if shared.fault.load(Ordering::Relaxed) != 0 {
            tell();
            return Ok(());
        }
    }
}

/// A player for a film that is not the one that is seen.
fn place(all: &mut Vec<Player>, cur: usize, film: &Path, new: impl Fn(&Path) -> Result<Player>) -> Result<usize> {
    if let Some(i) = (0..all.len()).find(|i| *i != cur && all[*i].film == film) {
        return Ok(i);
    }
    let p = new(film)?;
    if all.len() < 2 {
        all.push(p);
        return Ok(all.len() - 1);
    }
    let i = 1 - cur.min(1);
    all[i] = p;
    Ok(i)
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
