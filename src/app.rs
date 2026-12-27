use crate::audio::{microphones, Controls};
use crate::capture::display::{enumerate_displays, find_display};
use crate::clock::Sleeper;
use crate::encoder::cards;
use crate::engine::{Cmd, Engine, Event};
use crate::error::Error;
use crate::edit::{self, desk::{self, Ask, Desk, Do, Plan}, kitchen::Cook, source::Source, write::Progress};
use crate::{files, game};
use crate::gfx::{Canvas, Fonts};
use crate::keys;
use crate::owner::{self, Owner};
use crate::settings::{data_dir, Settings, *};
use crate::shell::{self, Beep, Tray};
use crate::stats::Stats;
use crate::text::{self, Texts};
use crate::update::{self, Update};
use crate::view::{self, *};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("BobinaWindow");
const WM_EVENT: u32 = WM_APP + 1;
const WM_THUMB: u32 = WM_APP + 2;
pub const WM_SHOW: u32 = WM_APP + 3;
const WM_LET_GO: u32 = WM_APP + 5;
const WM_FRESH: u32 = WM_APP + 6;
const WM_PLACED: u32 = WM_APP + 7;
const WM_PLAYER: u32 = WM_APP + 21;
const WM_STILL: u32 = WM_APP + 22;
const WM_MADE: u32 = WM_APP + 23;
const WM_FOUND: u32 = WM_APP + 24;

/// How long a page takes to give way to the next one.
const FADE_MS: u32 = 110;

const T_TICK: usize = 1;
const T_NOTICE: usize = 2;
const T_KEYS: usize = 3;
const T_SNACK: usize = 4;
const T_HELD: usize = 5;
const T_SAVED: usize = 6;
const T_STATS: usize = 7;
const T_UPDATE: usize = 8;
const T_AHEAD: usize = 9;
const T_AWAY: usize = 10;

/// When to look for a new version after the start, until there is an answer: the network may not be there yet.
/// From then on daily.
const LOOKS: [u32; 4] = [2_000, 15_000, 60_000, 180_000];
/// This long after the start a new version is put in place without asking.
const SOON: Duration = Duration::from_secs(300);
const DAY: u32 = 86_400_000;

/// The sign of saving is shown for at least this long, or a short replay would leave no trace of it.
const SAVING: Duration = Duration::from_millis(500);
/// Up to this age the overlay was opened just to save the replay.
const FRESH: Duration = Duration::from_secs(5);

/// Shortcuts of the open panel. They are taken as hot keys, so the game keeps the focus.
const NAV: [(i32, VIRTUAL_KEY); 6] =
    [(100, VK_UP), (101, VK_DOWN), (102, VK_RETURN), (103, VK_ESCAPE), (104, VK_LEFT), (105, VK_RIGHT)];

/// Added to those numbers for the same keys while Alt is still held down from opening the panel.
const WITH_ALT: i32 = 10;

type Thumb = (u64, usize, Option<Pixmap>);
/// Which page it is for, the film, the frame and its picture.
type Still = (u64, usize, usize, Pixmap);

struct Layer {
    hwnd: HWND,
    pix: Pixmap,
    hidden: bool,
}

/// Lies over the game while the overlay is open. The pointer, which games hide over their own window, is to be
/// seen on it, and a click beside the overlay closes it instead of going to the game.
struct Veil(HWND);

impl Veil {
    fn new(r: RECT, hidden: bool) -> Option<Self> {
        let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        unsafe {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let v = Self(CreateWindowExW(ex, w!("BobinaVeil"), w!(""), WS_POPUP, r.left, r.top, w, h, None, None, GetModuleHandleW(None).ok()?, None).ok()?);
            // The least that still takes the mouse; it cannot be seen.
            SetLayeredWindowAttributes(v.0, COLORREF(0), 1, LWA_ALPHA).ok()?;
            if hidden {
                let _ = SetWindowDisplayAffinity(v.0, WDA_EXCLUDEFROMCAPTURE);
            }
            let _ = SetWindowPos(v.0, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            Some(v)
        }
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// What the badges show and how: replay, recording, microphone, corner, colour.
type Badges = ([bool; 3], usize, usize);

pub struct App {
    hwnd: HWND,
    t: &'static Texts,
    set: Settings,
    path: PathBuf,
    st: Status,
    since: Instant,
    ui: Ui,
    fonts: Fonts,
    pix: Pixmap,
    k: f32,
    clips: Vec<Clip>,
    list: u64,
    screens: Vec<(String, String)>,
    mics: Vec<(String, String)>,
    engine: Option<Engine>,
    controls: Arc<Controls>,
    /// Settings of the picture changed during a recording: the replay restarts once it ends.
    stale: bool,
    panel: Option<(Layer, Panel)>,
    veil: Option<Veil>,
    /// Where the overlay was opened, and when.
    spot: Place,
    opened: Instant,
    note: Option<Layer>,
    badge: Option<(Layer, Badges)>,
    stats: Option<(Layer, Stats)>,
    cards: Vec<String>,
    fresh: Option<Update>,
    /// The new version, once it is in place.
    ready: Option<PathBuf>,
    /// Whether new versions may be put in place right after the start, and whether that is going on.
    auto: bool,
    quiet: bool,
    /// How often was looked for one since the start; past the end of the list once there was an answer.
    looks: usize,
    /// Bottom of the statistics, where a notice in the same corner begins.
    below: i32,
    /// The last picture of the window, fading out.
    fade: Option<(Pixmap, Instant)>,
    /// Milliseconds between two ticks of the timer that runs now, 0 if none.
    beat: u32,
    /// The shortcut that is still held down.
    held: Option<i32>,
    held_key: i32,
    /// When the replay began to be saved, and how that ended if it was too quick to show.
    saving: Instant,
    late: Option<crate::error::Result<PathBuf>>,
    born: Instant,
    tray: Option<Tray>,
    drag: Option<Act>,
    /// The page on which films are cut, while it is open. The window is larger then.
    desk: Option<Box<Desk>>,
    /// Tells the pages apart, and ends the work that is only for the last one.
    desks: u64,
    leave: Arc<AtomicBool>,
    /// The page for cutting has let go of the card, because another program is in front.
    asleep: bool,
    /// Pages that were left with something changed, by the film they began with.
    drafts: Vec<(PathBuf, Box<Desk>)>,
    /// Makes ahead what the film will need, and what it was told last.
    cook: Option<Cook>,
    cooked: Option<(Plan, usize)>,
    /// A film for a new page is being opened.
    opening: bool,
    /// While the window is pulled larger: by which edge, from what, and where the mouse was.
    pull: Option<((i32, i32), RECT, POINT)>,
    /// Where the window was before it took the whole screen.
    full: Option<RECT>,
    /// When its head was pressed last.
    head: Option<Instant>,
    /// First half of a letter that takes two.
    half: Option<u16>,
    spun: Instant,
    taskbar: u32,
}

/// A film or a picture that was read in the background.
enum Found {
    Film(Source),
    Picture(Pixmap),
}

/// For which page it is, or none for a new one.
type Find = (Option<u64>, PathBuf, crate::error::Result<Found>);

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

impl Layer {
    fn new(class: PCWSTR, clicks: bool) -> Option<Self> {
        let mut ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        if !clicks {
            ex |= WS_EX_TRANSPARENT;
        }
        let hwnd = unsafe {
            CreateWindowExW(ex, class, w!(""), WS_POPUP, 0, 0, 1, 1, None, None, GetModuleHandleW(None).ok()?, None).ok()?
        };
        Some(Self { hwnd, pix: Pixmap::new(1, 1)?, hidden: false })
    }

    /// Hidden from every recording and screenshot, still seen on the screen.
    fn hide(&mut self, on: bool) {
        if on != self.hidden {
            self.hidden = on;
            unsafe {
                let _ = SetWindowDisplayAffinity(self.hwnd, if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
            }
        }
    }

    /// Shows the picture at (x, y). The window never takes the focus, so an exclusive full-screen
    /// game has no reason to leave its mode.
    fn put(&self, x: i32, y: i32) {
        self.steps(|show| show(x, y, 0, self.pix.width() as i32));
        self.raise();
    }

    fn raise(&self) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// Slides in from `edge`, the side of the monitor, or out to it. What is past the edge is cut
    /// off, so nothing shows on the monitor next to it. Only the place of a finished picture changes.
    fn slide(&self, x: i32, y: i32, edge: i32, right: bool, show: bool) {
        let w = self.pix.width() as i32;
        let way = if right { edge - x } else { x + w - edge };
        let ms = if show { 170.0 } else { 110.0 };
        let (from, sleep) = (Instant::now(), Sleeper::new());
        let mut first = true;
        self.steps(|put| loop {
            let t = (from.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
            let at = if show { (1.0 - t).powi(3) } else { t * t };
            let off = (way as f32 * at) as i32;
            let px = if right { x + off } else { x - off };
            let (l, r) = if right { (px, (px + w).min(edge)) } else { (px.max(edge), px + w) };
            if r > l {
                put(l, y, l - px, r - l);
                if std::mem::take(&mut first) {
                    self.raise();
                }
            }
            if t >= 1.0 {
                break;
            }
            // One step per picture of the screen; without the compositor, a steady pace instead.
            let before = Instant::now();
            let ok = unsafe { DwmFlush() }.is_ok();
            if !ok || before.elapsed().as_micros() < 1500 {
                sleep.wait(80_000);
            }
        });
    }

    /// Calls `f` with a function that shows `w` pixels of the picture from column `from` at (x, y).
    fn steps(&self, mut f: impl FnMut(&mut dyn FnMut(i32, i32, i32, i32))) {
        unsafe {
            let (w, h) = (self.pix.width() as i32, self.pix.height() as i32);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(dc, &header(w, h), DIB_RGB_COLORS, &mut bits, None, 0) {
                to_bgra(self.pix.data(), std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize));
                let old = SelectObject(dc, bmp);
                let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
                f(&mut |x, y, from, w| {
                    let (at, size, src) = (POINT { x, y }, SIZE { cx: w, cy: h }, POINT { x: from, y: 0 });
                    let _ = UpdateLayeredWindow(self.hwnd, screen, Some(&at), Some(&size), dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
                });
                SelectObject(dc, old);
                let _ = DeleteObject(bmp);
            }
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub fn header(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn to_bgra(src: &[u8], out: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
    }
}

fn post(h: isize, msg: u32, data: *mut core::ffi::c_void) {
    unsafe {
        let _ = PostMessageW(HWND(h as *mut _), msg, WPARAM(0), LPARAM(data as isize));
    }
}

/// The area of a monitor, the part without the taskbar, and the scale.
#[derive(Clone, Copy, Default)]
struct Place {
    all: RECT,
    work: RECT,
    k: f32,
}

fn place(m: HMONITOR) -> Place {
    unsafe {
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut i);
        let (mut dx, mut dy) = (96, 96);
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(m, windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        // Readable on a screen a game has put into a low or a very high resolution.
        let h = (i.rcMonitor.bottom - i.rcMonitor.top) as f32;
        let k = (dx as f32 / 96.0).max(h / 1300.0).min((h / 480.0).max(0.75));
        Place { all: i.rcMonitor, work: i.rcWork, k }
    }
}

/// The monitor under the game.
fn monitor() -> Place {
    place(unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) })
}

/// What the drawing needs, borrowed field by field: the canvas borrows the rest.
macro_rules! data {
    ($s:ident) => {
        Data {
            t: $s.t,
            set: &$s.set,
            st: &$s.st,
            clips: &$s.clips,
            screens: &$s.screens,
            mics: &$s.mics,
            cards: &$s.cards,
            spin: $s.born.elapsed().as_secs_f32() * 400.0 % 360.0,
        }
    };
}

impl App {
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            self.tick_clock();
            let (w, h) = self.side();
            let (w, h) = ((w * self.k).round() as u32, (h * self.k).round() as u32);
            if self.pix.width() != w || self.pix.height() != h {
                if let Some(p) = Pixmap::new(w, h) {
                    self.pix = p;
                }
            }
            let mut canvas = Canvas::new(&mut self.pix, &mut self.fonts, self.k);
            if let Some(d) = &mut self.desk {
                d.draw(&mut canvas, self.t, view::accent(&self.set));
            } else {
                let d = data!(self);
                self.ui.draw(&mut canvas, &d);
            }
            let mut out = vec![0; self.pix.data().len()];
            to_bgra(self.pix.data(), &mut out);
            if let Some((old, since)) = &self.fade {
                let t = since.elapsed().as_millis() as u32 * 256 / FADE_MS;
                if t >= 256 || old.data().len() != out.len() {
                    self.fade = None;
                } else {
                    for (o, n) in old.data().chunks_exact(4).zip(out.chunks_exact_mut(4)) {
                        for (n, o) in n.iter_mut().zip([o[2], o[1], o[0]]) {
                            *n = ((*n as u32 * t + o as u32 * (256 - t)) >> 8) as u8;
                        }
                    }
                }
            }
            SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, out.as_ptr() as *const _, &header(w as i32, h as i32), DIB_RGB_COLORS);
            let _ = EndPaint(self.hwnd, &ps);
        }
        self.timer();
    }

    /// The next picture of the window blends over from the current one.
    fn blend(&mut self) {
        if self.visible() && self.pix.width() > 1 {
            self.fade = Some((self.pix.clone(), Instant::now()));
        }
    }

    fn tick_clock(&mut self) {
        self.st.secs = if self.st.recording { self.since.elapsed().as_secs() } else { 0 };
    }

    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() }
    }

    /// Runs the timer only while something on the screen moves, and no faster than it needs.
    fn timer(&mut self) {
        self.simmer();
        let win = self.visible();
        let home = win && self.ui.page == Page::Home && self.desk.is_none();
        let desk = win && self.desk.as_ref().is_some_and(|d| d.busy());
        let panel = self.panel.as_ref().map(|p| p.1.motion.busy);
        let ms = if win && (self.ui.motion.busy || self.fade.is_some()) || panel == Some(true) || desk {
            15
        } else if self.st.saving && (home || panel.is_some()) || self.st.updating && home {
            33
        } else if self.st.recording && home {
            50
        } else if self.st.recording && panel.is_some() {
            500
        } else {
            0
        };
        if ms != self.beat {
            self.beat = ms;
            unsafe {
                if ms > 0 {
                    SetTimer(self.hwnd, T_TICK, ms, None);
                } else {
                    let _ = KillTimer(self.hwnd, T_TICK);
                }
            }
        }
    }

    fn on_tick(&mut self) {
        let dt = self.spun.elapsed().as_secs_f32().min(0.2);
        self.spun = Instant::now();
        if self.st.recording {
            self.ui.turn = (self.ui.turn + dt * 36.0) % 360.0;
        }
        let before = self.st.secs;
        self.tick_clock();
        if self.desk.is_none() || self.fade.is_some() || self.desk.as_ref().is_some_and(|d| d.saving.is_some()) {
            self.redraw();
        }
        self.watch();
        if self.panel.as_ref().is_some_and(|p| p.1.motion.busy || self.st.saving || before != self.st.secs) {
            self.draw_panel();
        }
        self.timer();
    }

    // ---- engine

    fn apply_sound(&self) {
        let v = |on: bool, v: u32| if on { v } else { 0 };
        self.controls.sound.store(v(self.set.sound, self.set.sound_volume), Ordering::Relaxed);
        self.controls.mic.store(v(self.set.mic, self.set.mic_volume), Ordering::Relaxed);
    }

    fn engine(&mut self) -> Option<&Engine> {
        if self.engine.is_none() {
            let h = self.hwnd.0 as isize;
            let notify = Arc::new(move |e: Event| post(h, WM_EVENT, Box::into_raw(Box::new(e)) as *mut _));
            match Engine::start(self.set.clone(), self.controls.clone(), notify) {
                Ok(e) => self.engine = Some(e),
                Err(e) => self.fail(&e),
            }
        }
        self.engine.as_ref()
    }

    /// Lets the engine go when nothing needs it. It holds the encoder, so it is not kept for later.
    fn rest(&mut self) {
        if !self.st.recording && !self.st.busy && !self.st.replay {
            if let Some(e) = self.engine.take() {
                std::thread::spawn(move || e.finish());
            }
        }
    }

    /// Where the next file goes.
    fn folder(&self) -> PathBuf {
        match game::current().filter(|_| self.set.games) {
            Some(g) => self.set.folder.join(g),
            None => self.set.folder.clone(),
        }
    }

    fn record(&mut self) {
        if self.st.busy {
            return;
        }
        self.st.busy = true;
        if self.st.recording {
            if let Some(e) = &self.engine {
                e.send(Cmd::Stop);
            }
        } else {
            if self.set.beep {
                shell::beep(Beep::Start);
            }
            let p = files::new_path(&self.folder(), "", self.set.format.ext());
            if let Some(e) = self.engine() {
                e.send(Cmd::Record(p));
            }
        }
        self.redraw();
    }

    fn sync_replay(&mut self) {
        let sec = self.set.replay_sec;
        if self.set.replay {
            self.st.replay = true;
            if let Some(e) = self.engine() {
                e.send(Cmd::Replay(Some(sec)));
            }
        } else {
            self.st.replay = false;
            if let Some(e) = &self.engine {
                e.send(Cmd::Replay(None));
            }
            self.rest();
        }
    }

    fn save_replay(&mut self) {
        if !self.st.replay {
            return self.say(self.t.replay_off, false);
        }
        // One at a time: whoever clicks again only sees that it is being done.
        if self.st.saving {
            return;
        }
        let p = files::new_path(&self.folder(), self.t.replay, self.set.format.ext());
        // Nobody wants to see the overlay slide in at the end of the replay.
        let open = self.opened.elapsed();
        let cut = if self.panel.is_some() && open < FRESH { open } else { Duration::ZERO };
        if let Some(e) = &self.engine {
            e.send(Cmd::Save(p, cut));
            self.st.saving = true;
            self.saving = Instant::now();
        }
        self.draw_panel();
        self.redraw();
        self.timer();
    }

    fn shot(&mut self) {
        let p = files::new_path(&self.folder(), self.t.shot, "png");
        let (d, c, h) = (self.set.display.clone(), self.set.cursor, self.hwnd.0 as isize);
        for l in self.layers() {
            l.hide(true);
        }
        std::thread::spawn(move || {
            // Until the screen is drawn without the overlay.
            std::thread::sleep(Duration::from_millis(60));
            let r = crate::shot::take(&d, c, &p).map(|_| p);
            post(h, WM_EVENT, Box::into_raw(Box::new(Event::Shot(r))) as *mut _);
        });
    }

    fn layers(&mut self) -> impl Iterator<Item = &mut Layer> {
        let badge = self.badge.as_mut().map(|b| &mut b.0);
        let stats = self.stats.as_mut().map(|s| &mut s.0);
        self.panel.as_mut().map(|p| &mut p.0).into_iter().chain(self.note.as_mut()).chain(badge).chain(stats)
    }

    /// Keeps our own windows out of the recording. Other programs may take a picture of the
    /// overlay as long as no recording runs; the signs would be in every replay, so they hide earlier.
    fn hide(&mut self) {
        let recording = self.set.hide && self.st.recording;
        let any = recording || self.set.hide && self.st.replay;
        if let Some((l, _)) = &mut self.panel {
            l.hide(recording);
        }
        if let Some(v) = &self.veil {
            unsafe {
                let _ = SetWindowDisplayAffinity(v.0, if recording { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
            }
        }
        for l in self.note.iter_mut().chain(self.badge.as_mut().map(|b| &mut b.0)).chain(self.stats.as_mut().map(|s| &mut s.0)) {
            l.hide(any);
        }
    }

    /// Shows the signs of what runs. `again` places them anew, for example on a changed screen.
    fn badges(&mut self, again: bool) {
        let s = &self.set;
        let mic = s.mic && (self.st.recording || self.st.replay);
        let want: Badges = ([self.st.replay, self.st.recording, mic], s.corner, s.color);
        if !s.badges || want.0 == [false; 3] {
            self.badge = None;
        } else if again || self.badge.as_ref().is_none_or(|b| b.1 != want) {
            let Ok(d) = find_display(&s.display) else { return };
            let p = place(d.monitor());
            let (w, h) = view::badges_size(want.0);
            let (w, h) = ((w * p.k).ceil() as u32, (h * p.k).ceil() as u32);
            let l = self.badge.take().map(|b| b.0).or_else(|| Layer::new(w!("BobinaLayer"), false));
            let (Some(mut l), Some(pix)) = (l, Pixmap::new(w, h)) else { return };
            l.pix = pix;
            view::badges(&mut Canvas::new(&mut l.pix, &mut self.fonts, p.k), want.0, view::accent(&self.set));
            let m = (10.0 * p.k) as i32;
            let x = if want.1 % 2 == 0 { p.work.left + m } else { p.work.right - m - w as i32 };
            let y = if want.1 < 2 { p.work.top + m } else { p.work.bottom - m - h as i32 };
            // Hidden before it is seen for the first time.
            l.hide(self.set.hide && (self.st.recording || self.st.replay));
            l.put(x, y);
            self.badge = Some((l, want));
        }
    }

    /// Shows or takes away the statistics.
    fn sync_stats(&mut self) {
        unsafe {
            if !self.set.stats || self.set.lines == [false; LINES.len()] {
                self.stats = None;
                self.below = 0;
                let _ = KillTimer(self.hwnd, T_STATS);
                return;
            }
            if self.stats.is_none() {
                let (Some(l), Some(s)) = (Layer::new(w!("BobinaLayer"), false), Stats::new()) else {
                    self.set.stats = false;
                    return self.fail(&Error::NoGpu);
                };
                self.stats = Some((l, s));
                // Rates need a moment to be counted.
                SetTimer(self.hwnd, T_STATS, 300, None);
            } else {
                self.draw_stats();
            }
        }
    }

    fn draw_stats(&mut self) {
        let Some((l, s)) = &mut self.stats else { return };
        let r = s.read();
        let gb = |b: u64| format!("{:.1} {}", b as f64 / (1u64 << 30) as f64, self.t.gb);
        let values = [
            [r.fps.map_or("-".into(), |n| n.to_string()), String::new()],
            [format!("{}%", r.gpu), r.degrees.map_or(String::new(), |d| format!("{d}°"))],
            [format!("{}%", r.cpu), String::new()],
            [gb(r.video.0), String::new()],
            [gb(r.memory.0), String::new()],
        ];
        let p = monitor();
        let (w, h) = view::stats_size(&self.set);
        let (w, h) = ((w * p.k).ceil() as u32, (h * p.k).ceil() as u32);
        if l.pix.width() != w || l.pix.height() != h {
            let Some(pix) = Pixmap::new(w, h) else { return };
            l.pix = pix;
        }
        view::stats(&mut Canvas::new(&mut l.pix, &mut self.fonts, p.k), &self.set, &values);
        let (m, at) = ((10.0 * p.k) as i32, self.set.stats_corner);
        // The badges keep the corner itself.
        let past = if self.badge.as_ref().is_some_and(|b| b.1 .1 == at) { (28.0 * p.k) as i32 + m / 2 } else { 0 };
        let x = if at % 2 == 0 { p.work.left + m } else { p.work.right - m - w as i32 };
        let y = if at < 2 { p.work.top + m + past } else { p.work.bottom - m - past - h as i32 };
        l.hide(self.set.hide && (self.st.recording || self.st.replay));
        l.put(x, y);
        self.below = if at == 1 { y + h as i32 } else { 0 };
    }

    // ---- new versions

    fn look_for_update(&mut self) {
        if !self.set.updates || self.st.fresh.is_some() {
            return;
        }
        let h = self.hwnd.0 as isize;
        std::thread::spawn(move || match update::look(update::REPO) {
            Ok(Some(u)) => post(h, WM_FRESH, Box::into_raw(Box::new(u)) as *mut _),
            Ok(None) => post(h, WM_FRESH, std::ptr::null_mut()),
            Err(e) => tracing::info!("no answer about new versions: {e}"),
        });
    }

    /// There is a new version. Right after the start nothing is lost by changing over at once.
    fn found(&mut self, u: Update) {
        tracing::info!("version {} is there", u.version);
        self.st.fresh = Some(u.version.clone());
        self.fresh = Some(u);
        if self.auto && self.born.elapsed() < SOON && self.idle() {
            self.quiet = true;
            self.update();
        }
        self.redraw();
    }

    fn idle(&self) -> bool {
        !self.st.recording && !self.st.busy && !self.st.saving && self.desk.is_none() && self.drafts.is_empty()
    }

    fn update(&mut self) {
        if self.st.updating || !self.idle() {
            return;
        }
        let h = self.hwnd.0 as isize;
        // It may have been put in place during a recording and only waits to be started.
        if let Some(exe) = self.ready.clone() {
            return post(h, WM_PLACED, Box::into_raw(Box::new(Ok::<_, String>(exe))) as *mut _);
        }
        let Some(u) = self.fresh.clone() else { return };
        self.st.updating = true;
        self.redraw();
        self.timer();
        std::thread::spawn(move || {
            let r = update::install(&u);
            post(h, WM_PLACED, Box::into_raw(Box::new(r)) as *mut _);
        });
    }

    /// True if the new version was started and this one has to go.
    fn placed(&mut self, r: Result<PathBuf, String>) -> bool {
        self.st.updating = false;
        self.redraw();
        let quiet = std::mem::take(&mut self.quiet);
        if let Ok(exe) = &r {
            self.ready = Some(exe.clone());
            if !self.idle() {
                return false;
            }
        }
        let started = r.and_then(|exe| {
            let mut c = std::process::Command::new(exe);
            c.arg("--updated");
            if !self.visible() {
                c.arg("--tray");
            } else if unsafe { GetForegroundWindow() } != self.hwnd {
                c.arg("--behind");
            }
            c.spawn().map_err(|e| e.to_string())
        });
        if let Err(e) = started {
            tracing::error!("update: {e}");
            if !quiet {
                self.say(self.t.e_other, false);
                files::open(&update::page());
            }
            return false;
        }
        true
    }

    fn restart(&mut self) {
        if self.st.recording || self.st.busy {
            self.stale = true;
        } else if let Some(e) = self.engine.take() {
            std::thread::spawn(move || e.finish());
            self.sync_replay();
        }
    }

    fn event(&mut self, e: Event) {
        tracing::info!("{e:?}");
        match e {
            Event::Started => {
                self.blend();
                self.st.busy = false;
                self.st.recording = true;
                self.since = Instant::now();
                self.spun = self.since;
                self.say(self.t.started, true);
            }
            Event::Stopped(r) => {
                self.blend();
                self.st.busy = false;
                self.st.recording = false;
                match r {
                    Ok(_) => {
                        if self.set.beep {
                            shell::beep(Beep::Stop);
                        }
                        self.say(self.t.saved, false)
                    }
                    Err(e) => self.fail(&e),
                }
                self.reload();
                if std::mem::take(&mut self.stale) {
                    self.restart();
                }
                self.rest();
            }
            Event::Saved(r) if self.saving.elapsed() < SAVING => {
                self.late = Some(r);
                unsafe {
                    SetTimer(self.hwnd, T_SAVED, SAVING.as_millis() as u32, None);
                }
                return;
            }
            Event::Saved(r) => {
                self.st.saving = false;
                self.done(r, self.t.saved);
            }
            Event::Shot(r) => self.done(r, self.t.shot_saved),
            Event::Failed(e) => {
                self.st = Status { taken: self.st.taken, holder: self.st.holder, fresh: self.st.fresh.take(), updating: self.st.updating, ..Default::default() };
                self.engine = None;
                self.stale = false;
                // Not saved: after a restart it is tried again.
                self.set.replay = false;
                self.fail(&e);
            }
        }
        self.badges(false);
        self.hide();
        self.timer();
        self.draw_panel();
        self.redraw();
    }

    fn done(&mut self, r: crate::error::Result<PathBuf>, text: &str) {
        match r {
            Ok(_) => {
                if self.set.beep {
                    shell::beep(Beep::Done);
                }
                self.say(text, false);
                self.reload();
            }
            Err(e) => self.fail(&e),
        }
    }

    fn fail(&mut self, e: &Error) {
        tracing::error!("{e}");
        self.say(e.text(self.t), false);
    }

    /// In the window if it is in front, otherwise in the corner of the screen.
    fn say(&mut self, s: &str, live: bool) {
        unsafe {
            if GetForegroundWindow() == self.hwnd && self.visible() {
                self.note = None;
                match &mut self.desk {
                    Some(d) => d.notice = Some(s.to_string()),
                    None => self.ui.notice = Some(s.to_string()),
                }
                SetTimer(self.hwnd, T_SNACK, 2000, None);
                self.redraw();
                return;
            }
        }
        let Place { all: r, k, .. } = monitor();
        let (w, h) = view::notice_size(&mut self.fonts, s);
        let Some(mut l) = self.note.take().or_else(|| Layer::new(w!("BobinaLayer"), false)) else { return };
        let (pw, ph) = ((w * k).ceil() as u32, (h * k).ceil() as u32);
        if let Some(p) = Pixmap::new(pw, ph) {
            l.pix = p;
            let mark = if live { view::accent(&self.set) } else { crate::gfx::DIM };
            view::notice(&mut Canvas::new(&mut l.pix, &mut self.fonts, k), s, mark);
            let m = (20.0 * k) as i32;
            l.hide(self.set.hide && (self.st.recording || self.st.replay));
            l.put(r.right - m - pw as i32, if self.below > r.top { self.below + m / 2 } else { r.top + m });
        }
        self.note = Some(l);
        unsafe {
            SetTimer(self.hwnd, T_NOTICE, 1800, None);
        }
    }

    // ---- panel

    fn toggle_panel(&mut self) {
        if self.panel.is_some() {
            return self.close_panel();
        }
        if self.set.gallery {
            self.reload();
        }
        let Some(mut l) = Layer::new(w!("BobinaPanel"), true) else { return };
        let hidden = self.set.hide && self.st.recording;
        l.hide(hidden);
        self.panel = Some((l, Panel::new()));
        self.spot = monitor();
        self.veil = Veil::new(self.spot.all, hidden);
        self.opened = Instant::now();
        for (id, k) in NAV {
            unsafe {
                // Only walking through the rows goes on as long as the key is held.
                let once = if matches!(k, VK_UP | VK_DOWN) { HOT_KEY_MODIFIERS(0) } else { MOD_NOREPEAT };
                let _ = RegisterHotKey(self.hwnd, id, once, k.0 as u32);
                let _ = RegisterHotKey(self.hwnd, id + WITH_ALT, once | MOD_ALT, k.0 as u32);
            }
        }
        self.slide(true);
        self.timer();
    }

    fn close_panel(&mut self) {
        if self.panel.is_none() {
            return;
        }
        for (id, _) in NAV {
            keys::unregister(self.hwnd, id);
            keys::unregister(self.hwnd, id + WITH_ALT);
        }
        self.veil = None;
        self.slide(false);
        self.panel = None;
        self.timer();
    }

    fn slide(&mut self, show: bool) {
        let Some((x, y)) = self.render_panel() else { return };
        let right = self.set.right;
        let edge = if right { self.spot.all.right } else { self.spot.all.left };
        if let Some((l, _)) = &self.panel {
            l.slide(x, y, edge, right, show);
        }
    }

    /// Draws the overlay into its picture and says where that belongs.
    fn render_panel(&mut self) -> Option<(i32, i32)> {
        self.tick_clock();
        let Place { all: r, k, .. } = self.spot;
        let d = data!(self);
        let (l, p) = self.panel.as_mut()?;
        let (w, h) = ((PANEL_W * k).ceil() as u32, (Panel::height(&d) * k).ceil() as u32);
        if l.pix.width() != w || l.pix.height() != h {
            l.pix = Pixmap::new(w, h)?;
        }
        p.draw(&mut Canvas::new(&mut l.pix, &mut self.fonts, k), &d);
        let m = (16.0 * k) as i32;
        Some((if self.set.right { r.right - m - w as i32 } else { r.left + m }, r.top + m))
    }

    fn draw_panel(&mut self) {
        let at = self.render_panel();
        if let (Some((x, y)), Some((l, _))) = (at, &self.panel) {
            l.put(x, y);
        }
    }

    fn panel_key(&mut self, k: VIRTUAL_KEY) {
        let list = Panel::items(&data!(self));
        let Some((_, p)) = &mut self.panel else { return };
        let n = list.len();
        let at = list.iter().position(|i| *i == p.at).unwrap_or(0);
        match k {
            VK_UP => p.at = list[(at + n - 1) % n],
            VK_DOWN => p.at = list[(at + 1) % n],
            VK_ESCAPE => return self.close_panel(),
            VK_LEFT if p.at == Item::Save => p.at = Item::Replay,
            VK_RIGHT if p.at == Item::Replay && self.st.replay => p.at = Item::Save,
            VK_RETURN => return self.panel_do(list[at]),
            _ => return,
        }
        self.draw_panel();
        self.timer();
    }

    fn panel_do(&mut self, i: Item) {
        match i {
            Item::Close => self.close_panel(),
            Item::Setup => {
                self.close_panel();
                self.goto(|u| u.overlay_at);
                self.show();
            }
            Item::Gallery => {
                self.close_panel();
                self.show_folder();
            }
            Item::Clip(n) => {
                self.close_panel();
                if let Some(c) = self.clips.get(n) {
                    files::reveal(&c.path);
                }
            }
            Item::Record => {
                self.close_panel();
                self.record();
            }
            Item::Save => self.save_replay(),
            Item::Shot => self.shot(),
            Item::Replay => self.flip(Switch::Replay),
            Item::Mic => self.flip(Switch::Mic),
            Item::Stats => self.flip(Switch::Stats),
        }
    }

    fn panel_mouse(&mut self, x: f32, y: f32, click: bool) {
        let k = self.spot.k;
        let Some((_, p)) = &mut self.panel else { return };
        let Some(i) = p.hits.iter().rfind(|h| h.0.has(x / k, y / k)).map(|h| h.1) else { return };
        if p.at != i {
            p.at = i;
            self.draw_panel();
        }
        if click {
            self.panel_do(i);
        }
    }

    // ---- cutting films

    /// Width and height of the window, before it is scaled.
    fn side(&self) -> (f32, f32) {
        self.desk.as_ref().map_or((W, H), |d| d.side())
    }

    /// Gives the window the size of what it shows, around the same middle but within the screen.
    fn reshape(&mut self) {
        unsafe {
            let p = place(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST));
            let (aw, ah) = ((p.work.right - p.work.left) as f32, (p.work.bottom - p.work.top) as f32);
            self.k = GetDpiForWindow(self.hwnd) as f32 / 96.0;
            self.full = None;
            if let Some(d) = &mut self.desk {
                self.k = self.k.min(aw / desk::LEAST_W).min(ah / desk::LEAST_H);
                d.resize((self.set.desk.0 as f32).min(aw / self.k), (self.set.desk.1 as f32).min(ah / self.k));
            }
            let (w, h) = self.side();
            let (w, h) = ((w * self.k).round() as i32, (h * self.k).round() as i32);
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            let at = |mid: i32, long: i32, from: i32, to: i32| (mid - long / 2).min(to - long).max(from);
            let x = at((r.left + r.right) / 2, w, p.work.left, p.work.right);
            let y = at((r.top + r.bottom) / 2, h, p.work.top, p.work.bottom);
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.redraw();
    }

    /// The page takes up what the window has.
    fn fill(&mut self, w: i32, h: i32) {
        if let Some(d) = &mut self.desk {
            d.resize(w as f32 / self.k, h as f32 / self.k);
            self.fade = None;
            self.redraw();
        }
    }

    /// The whole screen, or back to where the window was.
    fn whole(&mut self) {
        unsafe {
            let r = match self.full.take() {
                Some(r) => r,
                None => {
                    let mut r = RECT::default();
                    let _ = GetWindowRect(self.hwnd, &mut r);
                    self.full = Some(r);
                    place(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST)).work
                }
            };
            let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            self.fill(r.right - r.left, r.bottom - r.top);
        }
    }

    /// The edge of the window that lies there: -1, 0 or 1 across and down.
    fn edge(&self, x: f32, y: f32) -> Option<(i32, i32)> {
        if self.desk.is_none() || self.full.is_some() {
            return None;
        }
        let (w, h) = self.side();
        let near = |v: f32, all: f32, by: f32| if v < by { -1 } else if v >= all - by { 1 } else { 0 };
        let mut e = (near(x, w, 5.0), near(y, h, 5.0));
        // The corners are easier to catch.
        if e.0 != 0 && e.1 == 0 {
            e.1 = near(y, h, 14.0);
        } else if e.1 != 0 && e.0 == 0 {
            e.0 = near(x, w, 14.0);
        }
        (e != (0, 0)).then_some(e)
    }

    fn pulled(&mut self) -> bool {
        let Some((e, was, from)) = self.pull else { return false };
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let (dx, dy) = (p.x - from.x, p.y - from.y);
            let least = ((desk::LEAST_W * self.k).ceil() as i32, (desk::LEAST_H * self.k).ceil() as i32);
            let mut r = was;
            match e.0 {
                -1 => r.left = (was.left + dx).min(was.right - least.0),
                1 => r.right = (was.right + dx).max(was.left + least.0),
                _ => {}
            }
            match e.1 {
                -1 => r.top = (was.top + dy).min(was.bottom - least.1),
                1 => r.bottom = (was.bottom + dy).max(was.top + least.1),
                _ => {}
            }
            let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            self.fill(r.right - r.left, r.bottom - r.top);
        }
        true
    }

    fn edit(&mut self, path: PathBuf) {
        match self.drafts.iter().position(|d| d.0 == path) {
            Some(n) => {
                let d = self.drafts.remove(n).1;
                self.begin(d);
            }
            None if !self.opening => {
                self.opening = true;
                self.find(path);
            }
            None => {}
        }
    }

    /// Reads a film or a picture without holding up the window.
    fn find(&self, path: PathBuf) {
        let (h, id) = (self.hwnd.0 as isize, self.desk.as_ref().map(|_| self.desks));
        std::thread::spawn(move || {
            use windows::Win32::System::Com::*;
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let r = if edit::is_film(&path) { Source::open(&path).map(Found::Film) } else { edit::look::picture(&path).map(Found::Picture) };
            let b: Find = (id, path, r);
            post(h, WM_FOUND, Box::into_raw(Box::new(b)) as *mut _);
        });
    }

    fn read(&mut self, (id, path, r): Find) {
        if id.is_none() {
            self.opening = false;
        }
        match (r, id, &mut self.desk) {
            (Err(e), ..) => self.fail(&e),
            (Ok(Found::Film(s)), None, None) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                self.begin(Box::new(Desk::new(name, s)));
            }
            (Ok(f), Some(id), Some(d)) if id == self.desks && d.saving.is_none() => match f {
                Found::Film(s) => {
                    let before = d.films.len();
                    let n = d.add_film(s);
                    if n == before {
                        self.stills(n);
                    }
                }
                Found::Picture(p) => d.add_picture(p),
            },
            _ => {}
        }
        self.redraw();
        self.timer();
    }

    fn begin(&mut self, mut d: Box<Desk>) {
        d.screen = Some(edit::play::Screen::new(self.hwnd, WM_PLAYER));
        self.asleep = false;
        self.fade = None;
        self.ui.mouse = None;
        self.desk = Some(d);
        self.desks += 1;
        self.leave = Arc::new(AtomicBool::new(false));
        self.cook = Some(Cook::default());
        self.cooked = None;
        self.reshape();
        let n = self.desk.as_mut().map_or(0, |d| {
            d.k = self.k;
            d.jump(d.at);
            d.films.len()
        });
        (0..n).for_each(|n| self.stills(n));
        self.timer();
    }

    /// While a game is in front, the page for cutting takes no video memory. The picture that is seen stays.
    fn doze(&mut self) {
        let mut pid = 0;
        unsafe {
            let _ = KillTimer(self.hwnd, T_AWAY);
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        }
        let Some(d) = &mut self.desk else { return };
        if self.asleep || pid == std::process::id() {
            return;
        }
        if d.saving.is_some() {
            return self.away();
        }
        d.sleep();
        if let Some(c) = &self.cook {
            c.rest();
        }
        (self.asleep, self.cooked) = (true, None);
        tracing::info!("the page for cutting lets go of the card");
        self.redraw();
        self.timer();
    }

    fn wake(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, T_AWAY);
        }
        if !std::mem::take(&mut self.asleep) {
            return;
        }
        if let Some(d) = &mut self.desk {
            d.screen = Some(edit::play::Screen::new(self.hwnd, WM_PLAYER));
            d.jump(d.at);
        }
        self.timer();
    }

    fn away(&self) {
        if self.desk.is_some() && !self.asleep {
            unsafe {
                SetTimer(self.hwnd, T_AWAY, 2000, None);
            }
        }
    }

    /// Whatever has changed is made ready a moment later.
    fn simmer(&mut self) {
        if self.asleep {
            return;
        }
        let Some(d) = &self.desk else { return };
        let busy = d.gripped().is_some();
        if let Some(c) = &self.cook {
            c.pause.store(busy || self.st.recording, Ordering::Relaxed);
            if busy || d.saving.is_some() || self.cooked.as_ref().is_some_and(|o| o.1 == d.films.len() && o.0 == d.plan) {
                return;
            }
            c.stop();
            self.cooked = Some((d.plan.clone(), d.films.len()));
            unsafe {
                SetTimer(self.hwnd, T_AHEAD, 400, None);
            }
        }
    }

    fn ahead(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, T_AHEAD);
        }
        if let (Some(c), Some(d), false) = (&self.cook, &self.desk, self.asleep) {
            if d.saving.is_none() {
                c.ahead(d.order(&self.set.gpu));
            }
        }
    }

    /// Has the small pictures of a film made for the line below.
    fn stills(&self, film: usize) {
        let Some(d) = &self.desk else { return };
        let (s, size) = (d.films[film].src.clone(), d.still_size(film));
        let (h, id, stop) = (self.hwnd.0 as isize, self.desks, self.leave.clone());
        let begun = d.screen.as_ref().map(|s| s.begun());
        std::thread::spawn(move || {
            // The film itself comes first.
            let from = Instant::now();
            while begun.as_ref().is_some_and(|b| !b()) && from.elapsed().as_millis() < 1500 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let r = edit::play::stills(&s, size, &stop, |n, p| {
                let b: Still = (id, film, n, p);
                post(h, WM_STILL, Box::into_raw(Box::new(b)) as *mut _);
            });
            if let Err(e) = r {
                tracing::warn!("small pictures: {e}");
            }
        });
    }

    fn leave(&mut self) {
        self.leave.store(true, Ordering::Relaxed);
        let Some(mut d) = self.desk.take() else { return };
        d.rest();
        (self.cook, self.cooked, self.pull) = (None, None, None);
        if d.touched() {
            d.notice = None;
            self.drafts.push((d.films[0].src.path.clone(), d));
            if self.drafts.len() > 8 {
                self.drafts.remove(0);
            }
        }
        self.fade = None;
        self.reshape();
        self.reload();
        self.timer();
    }

    /// Looks after the player.
    fn watch(&mut self) {
        let Some(d) = &mut self.desk else { return };
        match d.tick() {
            Ok(true) => self.redraw(),
            Ok(false) => {}
            Err(code) => {
                tracing::error!("the player gave up: {code:x}");
                let e = Error::CodecUnsupported(d.films[0].src.codec.label());
                self.fail(&e);
            }
        }
        self.timer();
    }

    /// Writes the film, or stops doing so.
    fn make(&mut self) {
        let Some(d) = &mut self.desk else { return };
        if let Some(p) = &d.saving {
            return p.stop.store(true, Ordering::Relaxed);
        }
        d.play(false);
        let state = Arc::new(Progress::default());
        d.saving = Some(state.clone());
        d.notice = None;
        let (to, h) = (edit::beside(&d.films[0].src.path), self.hwnd.0 as isize);
        if let Some(c) = &self.cook {
            c.save(d.order(&self.set.gpu), to, state, Box::new(move |r| post(h, WM_MADE, Box::into_raw(Box::new(r)) as *mut _)));
        }
        self.redraw();
        self.timer();
    }

    fn made(&mut self, r: crate::error::Result<PathBuf>) {
        if let Some(d) = &mut self.desk {
            d.saving = None;
        }
        match r {
            Err(Error::Stopped) => {}
            r => self.done(r, self.t.saved),
        }
        self.redraw();
        self.timer();
    }

    /// Files that were chosen or dropped on the window.
    fn take_in(&mut self, list: Vec<PathBuf>) {
        for p in list {
            match &self.desk {
                None if edit::is_film(&p) => self.edit(p),
                Some(d) if d.saving.is_none() && (edit::is_film(&p) || edit::is_picture(&p)) => self.find(p),
                _ => {}
            }
        }
    }

    /// What the page asks for. Some of it has to wait until nothing holds the state.
    fn ask(&mut self, a: Ask) -> Option<Later> {
        match a {
            Ask::Move => {
                // Twice in a row, as everywhere.
                let twice = self.head.is_some_and(|t| t.elapsed().as_millis() < 400);
                self.head = (!twice).then(Instant::now);
                if twice {
                    self.whole();
                } else if self.full.is_none() {
                    return Some(Later::Move);
                }
            }
            Ask::Full => self.whole(),
            Ask::Import => return Some(Later::Choose(false)),
            Ask::Back => self.leave(),
            Ask::Save => self.make(),
            Ask::Minimize => self.act(Act::Minimize),
            Ask::Close => self.close(),
        }
        None
    }

    fn desk_key(&mut self, vk: u16) -> (bool, Option<Later>) {
        let Some(d) = &mut self.desk else { return (false, None) };
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let ctrl = down(VK_CONTROL);
        if ctrl && vk == b'V' as u16 {
            if let Some(s) = shell::pasted() {
                d.letter(&s);
            }
            self.redraw();
            return (true, None);
        }
        let (used, ask) = d.key(vk, ctrl, down(VK_SHIFT), self.t);
        let then = ask.and_then(|a| self.ask(a));
        self.redraw();
        self.timer();
        (used, then)
    }

    fn letter(&mut self, u: u16) {
        let Some(d) = &mut self.desk else { return };
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_MENU.0 as i32) >= 0 };
        if u < 32 || u == 127 || ctrl {
            return;
        }
        let pair = match self.half.take() {
            Some(h) => vec![h, u],
            None if (0xD800..0xDC00).contains(&u) => {
                self.half = Some(u);
                return;
            }
            None => vec![u],
        };
        if d.letter(&String::from_utf16_lossy(&pair)) {
            self.redraw();
        }
    }

    // ---- shortcuts

    fn bind(&mut self) {
        let mut taken = [false; KeyId::ALL.len()];
        for (n, id) in KeyId::ALL.iter().enumerate() {
            let s = self.set.keys.get(*id);
            keys::unregister(self.hwnd, n as i32 + 1);
            taken[n] = !s.is_empty() && !keys::register(self.hwnd, n as i32 + 1, s);
        }
        if taken != self.st.taken {
            for (n, id) in KeyId::ALL.iter().enumerate().filter(|k| taken[k.0]) {
                tracing::warn!("{} {n} is taken by another program", self.set.keys.get(*id));
            }
            self.st.taken = taken;
            self.redraw();
        }
        let held: Vec<&str> =
            KeyId::ALL.iter().enumerate().filter(|k| taken[k.0]).map(|k| self.set.keys.get(*k.1)).collect();
        let wait = self.st.holder.is_some_and(|h| h.wait);
        let holder = owner::find(&held).map(|o| Holder { name: o.name(), can: o.can_disable(), wait });
        if holder != self.st.holder && !(wait && holder.is_none()) {
            if let Some(h) = holder {
                tracing::info!("the shortcuts are held by {}", h.name);
            }
            self.st.holder = holder;
            self.redraw();
        }
        // Another program may let go of a key later, for example NVIDIA's overlay when it is turned off.
        unsafe {
            if taken.contains(&true) {
                SetTimer(self.hwnd, T_KEYS, 3000, None);
            } else {
                let _ = KillTimer(self.hwnd, T_KEYS);
            }
        }
    }

    fn disable(&mut self) {
        let Some(h) = self.st.holder.as_mut().filter(|h| h.can && !h.wait) else { return };
        h.wait = true;
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let ok = owner::disable_nvidia();
            unsafe {
                let _ = PostMessageW(HWND(hwnd as _), WM_LET_GO, WPARAM(ok as usize), LPARAM(0));
            }
        });
    }

    fn let_go(&mut self, ok: bool) {
        self.st.holder = None;
        if self.ui.key.is_none() {
            self.bind();
        }
        if ok {
            self.say(&format!("{} {}", Owner::Nvidia.name(), self.t.disabled), false);
        } else {
            self.say(self.t.e_other, false);
            if let Some(p) = owner::nvidia_app() {
                files::open(&p);
            }
        }
        self.redraw();
    }

    fn unbind(&self) {
        for n in 0..KeyId::ALL.len() {
            keys::unregister(self.hwnd, n as i32 + 1);
        }
    }

    fn hotkey(&mut self, id: i32, mods: u32, vk: i32) {
        // The key pressed in between makes Windows report a held shortcut again and again.
        if self.held == Some(id) {
            return;
        }
        let nav = NAV.iter().find(|n| n.0 == id || n.0 + WITH_ALT == id).map(|n| n.1);
        if !matches!(nav, Some(VK_UP | VK_DOWN)) {
            self.held = Some(id);
            self.held_key = vk;
            unsafe {
                SetTimer(self.hwnd, T_HELD, 25, None);
            }
        }
        if let Some(k) = nav {
            return self.panel_key(k);
        }
        if mods & (MOD_ALT.0 | MOD_WIN.0) != 0 {
            keys::quiet();
        }
        match KeyId::ALL.get(id as usize - 1) {
            Some(KeyId::Panel) => self.toggle_panel(),
            Some(KeyId::Record) => self.record(),
            Some(KeyId::Save) => self.save_replay(),
            Some(KeyId::Shot) => self.shot(),
            Some(KeyId::Mic) => {
                self.flip(Switch::Mic);
                self.say(if self.set.mic { self.t.mic_on } else { self.t.mic_off }, false);
            }
            Some(KeyId::Replay) => {
                self.flip(Switch::Replay);
                self.say(if self.set.replay { self.t.replay_on } else { self.t.replay_off }, false);
            }
            Some(KeyId::Stats) => self.flip(Switch::Stats),
            None => {}
        }
    }

    /// Returns true if the key was used.
    fn keydown(&mut self, vk: u16) -> bool {
        let Some(id) = self.ui.key else {
            if vk == VK_ESCAPE.0 && self.ui.pick.is_some() {
                self.ui.pick = None;
                self.redraw();
                return true;
            }
            return false;
        };
        if matches!(VIRTUAL_KEY(vk), VK_CONTROL | VK_SHIFT | VK_MENU | VK_LWIN | VK_RWIN) {
            return true;
        }
        let new = match VIRTUAL_KEY(vk) {
            VK_ESCAPE => None,
            VK_BACK | VK_DELETE => Some(String::new()),
            _ => match keys::pressed(vk) {
                Some(s) => Some(s),
                None => return true,
            },
        };
        self.ui.key = None;
        if let Some(s) = new {
            // The same shortcut cannot mean two things: the older one is cleared.
            for k in KeyId::ALL {
                if !s.is_empty() && k != id && self.set.keys.get(k) == s {
                    self.set.keys.set(k, String::new());
                }
            }
            self.set.keys.set(id, s.clone());
            self.keep();
            self.bind();
            if KeyId::ALL.iter().position(|k| *k == id).is_some_and(|n| self.st.taken[n]) {
                self.say(self.t.key_busy, false);
            }
        } else {
            self.bind();
        }
        self.redraw();
        true
    }

    // ---- window

    fn keep(&self) {
        if let Err(e) = self.set.save(&self.path) {
            tracing::error!("settings: {e}");
        }
    }

    fn look(&mut self) {
        let screen = self.t.screen;
        self.cards = cards().into_iter().map(|c| c.name).collect();
        self.screens = enumerate_displays()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(n, d)| (d.device_name.clone(), format!("{screen} {}, {} x {}", n + 1, d.width, d.height)))
            .collect();
    }

    fn reload(&mut self) {
        self.list += 1;
        self.ui.ask = None;
        let mut old = std::mem::take(&mut self.clips);
        self.clips = files::list(&self.set.folder);
        // The overlay shows only the newest; the rest waits until the page with the files is open.
        let most = if self.ui.page == Page::Files { usize::MAX } else { view::SHOWN };
        let mut want = Vec::new();
        for (n, c) in self.clips.iter_mut().enumerate() {
            match old.iter_mut().find(|o| o.path == c.path && o.bytes == c.bytes) {
                Some(o) if o.thumb.is_some() => c.thumb = o.thumb.take(),
                _ if n < most => want.push((n, c.path.clone())),
                _ => {}
            }
        }
        let (h, id, k) = (self.hwnd.0 as isize, self.list, self.k);
        std::thread::spawn(move || unsafe {
            use windows::Win32::System::Com::*;
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for (n, p) in want {
                let t = files::thumb(&p, (104.0 * k) as i32, (60.0 * k) as i32);
                let b: Thumb = (id, n, t);
                post(h, WM_THUMB, Box::into_raw(Box::new(b)) as *mut _);
            }
            CoUninitialize();
        });
    }

    fn flip(&mut self, s: Switch) {
        let t = &mut self.set;
        let v = match s {
            Switch::Cursor => &mut t.cursor,
            Switch::Added => &mut t.added,
            Switch::Replay => &mut t.replay,
            Switch::Sound => &mut t.sound,
            Switch::Mic => &mut t.mic,
            Switch::Separate => &mut t.separate,
            Switch::Autostart => &mut t.autostart,
            Switch::Tray => &mut t.tray,
            Switch::Beep => &mut t.beep,
            Switch::Gallery => &mut t.gallery,
            Switch::Badges => &mut t.badges,
            Switch::Hide => &mut t.hide,
            Switch::Stats => &mut t.stats,
            Switch::Games => &mut t.games,
            Switch::Updates => &mut t.updates,
        };
        *v = !*v;
        match s {
            Switch::Cursor => {
                if let Some(e) = &self.engine {
                    e.send(Cmd::Pointer(self.set.cursor));
                }
            }
            Switch::Added => crate::capture::guard::ADDED.store(self.set.added, Ordering::Relaxed),
            Switch::Replay => self.sync_replay(),
            Switch::Sound | Switch::Mic => self.apply_sound(),
            Switch::Separate => self.restart(),
            Switch::Autostart => shell::autostart(self.set.autostart),
            Switch::Stats => self.sync_stats(),
            Switch::Updates => self.look_for_update(),
            _ => {}
        }
        self.badges(false);
        self.hide();
        self.keep();
        self.draw_panel();
        self.redraw();
    }

    fn choose(&mut self, n: usize) {
        let Some(p) = self.ui.pick.take() else { return };
        let old = self.set.clone();
        let s = &mut self.set;
        match p {
            Pick::Gpu => s.gpu = n.checked_sub(1).and_then(|n| self.cards.get(n)).cloned().unwrap_or_default(),
            Pick::Screen => s.display = self.screens.get(n).map(|x| x.0.clone()).unwrap_or_default(),
            Pick::Size => s.size = SIZES[n],
            Pick::Rate => s.fps = RATES[n],
            Pick::Bitrate => s.mbps = BITRATES[n],
            Pick::Codec => s.codec = Codec::ALL[n],
            Pick::Format => s.format = Format::ALL[n],
            Pick::Length => s.replay_sec = REPLAYS[n],
            Pick::Side => s.right = n == 1,
            Pick::Place => s.corner = n,
            Pick::StatsPlace => s.stats_corner = n,
            Pick::Language => {
                s.lang = n.checked_sub(1).map_or(String::new(), |n| text::LANGS[n].0.into());
                self.t = text::pick(&s.lang);
            }
            Pick::Mic => {
                let m = n.checked_sub(1).and_then(|n| self.mics.get(n)).cloned().unwrap_or_default();
                (s.mic_device, s.mic_name) = m;
            }
        }
        if *s != old {
            self.keep();
            match p {
                Pick::Length if self.set.replay => self.sync_replay(),
                Pick::Length | Pick::Side | Pick::Place | Pick::StatsPlace => {}
                Pick::Language => self.look(),
                _ => self.restart(),
            }
            self.badges(p == Pick::Screen);
            self.draw_stats();
            self.draw_panel();
        }
        self.redraw();
    }

    fn act(&mut self, a: Act) {
        if !matches!(a, Act::AskDelete(_)) {
            self.ui.ask = None;
        }
        if self.ui.key.is_some() && !matches!(a, Act::EditKey(_)) {
            self.ui.key = None;
            self.bind();
        }
        if matches!(a, Act::Go(_) | Act::ToKeys | Act::Open(_) | Act::Choose(_) | Act::CloseSheet | Act::Color(_)) {
            self.blend();
        }
        match a {
            Act::Go(p) => {
                self.ui.page = p;
                self.ui.scroll = 0.0;
                match p {
                    Page::Files => self.reload(),
                    Page::Settings => self.look(),
                    Page::Home => {}
                }
                self.timer();
            }
            Act::ToKeys => self.goto(|u| u.keys_at),
            Act::Close => self.close(),
            Act::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                self.timer();
            },
            Act::Record => self.record(),
            Act::SaveReplay => self.save_replay(),
            Act::Flip(s) => self.flip(s),
            Act::Open(p) => {
                match p {
                    Pick::Mic => self.mics = microphones(),
                    Pick::Screen => self.look(),
                    _ => {}
                }
                self.ui.pick = Some(p);
            }
            Act::Choose(n) => self.choose(n),
            Act::CloseSheet => self.ui.pick = None,
            Act::EditKey(k) => {
                // Released first, or the current shortcuts would never arrive as keys.
                self.unbind();
                self.ui.key = if self.ui.key == Some(k) { None } else { Some(k) };
                if self.ui.key.is_none() {
                    self.bind();
                }
            }
            Act::ShowFolder => self.show_folder(),
            Act::Color(n) => {
                self.set.color = n;
                self.keep();
                self.badges(false);
                self.draw_stats();
                self.draw_panel();
            }
            Act::File(n) => {
                if let Some(c) = self.clips.get(n) {
                    files::open(&c.path);
                }
            }
            Act::Line(n) => {
                self.set.lines[n] = !self.set.lines[n];
                self.keep();
                self.sync_stats();
            }
            Act::Disable => self.disable(),
            Act::Update => self.update(),
            Act::AskDelete(n) => self.ui.ask = Some(n),
            Act::Edit(n) => {
                if let Some(p) = self.clips.get(n).map(|c| c.path.clone()) {
                    self.edit(p);
                }
            }
            Act::Slide(_) | Act::Drag | Act::Folder | Act::Delete(_) | Act::EditOther => {}
        }
        self.redraw();
    }

    fn show_folder(&self) {
        let _ = std::fs::create_dir_all(&self.set.folder);
        files::open(&self.set.folder);
    }

    /// Opens the settings at a group of them.
    fn goto(&mut self, at: fn(&Ui) -> f32) {
        self.look();
        self.ui.page = Page::Settings;
        self.ui.pick = None;
        // One pass to learn where the groups are, then there.
        let mut p = Pixmap::new(1, 1).unwrap();
        let d = data!(self);
        self.ui.draw(&mut Canvas::new(&mut p, &mut self.fonts, self.k), &d);
        self.ui.scroll = at(&self.ui);
        self.redraw();
    }

    fn volume(&mut self, what: Slider, x: f32) {
        let v = ((x - 30.0) / (W - 102.0) * 100.0).round().clamp(0.0, 100.0) as u32;
        match what {
            Slider::Sound => self.set.sound_volume = v,
            Slider::Mic => self.set.mic_volume = v,
            Slider::Opacity => {
                self.set.opacity = v.max(30);
                self.draw_panel();
            }
        }
        self.apply_sound();
        self.redraw();
    }

    fn close(&mut self) {
        unsafe {
            if self.set.tray {
                if let Some(d) = &mut self.desk {
                    d.play(false);
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.ui.mouse = None;
                self.timer();
                // Memory of a window nobody looks at.
                self.pix = Pixmap::new(1, 1).unwrap();
                for c in &mut self.clips {
                    c.thumb = None;
                }
                self.fonts = Fonts::default();
            } else {
                let _ = PostMessageW(self.hwnd, WM_COMMAND, WPARAM(shell::M_EXIT), LPARAM(0));
            }
        }
    }

    fn show(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(self.hwnd);
        }
        if self.ui.page == Page::Files {
            self.reload();
        }
        self.look();
        self.timer();
        self.redraw();
    }
}

/// What a handler may not do while the state is borrowed, because it runs its own message loop.
enum Later {
    Menu,
    Folder,
    Delete(usize),
    Move,
    Exit,
    /// Only a film, or a picture as well.
    Choose(bool),
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn later(hwnd: HWND, l: Later) {
    match l {
        Later::Menu => {
            let Some((tray, t, rec, v)) = with(|a| (a.tray.take(), a.t, a.st.recording, a.st.fresh.clone())) else { return };
            if let Some(tray) = tray {
                tray.menu(t, rec, v);
                with(|a| a.tray = Some(tray));
            }
        }
        Later::Folder => {
            let now = with(|a| a.set.folder.clone()).unwrap_or_default();
            if let Some(p) = files::choose_folder(hwnd, &now) {
                with(|a| {
                    a.set.folder = p;
                    a.keep();
                    a.reload();
                    a.redraw();
                });
            }
        }
        Later::Delete(n) => {
            let Some(Some(p)) = with(|a| a.clips.get(n).map(|c| c.path.clone())) else { return };
            files::recycle(hwnd, &p);
            with(|a| {
                a.reload();
                a.redraw();
            });
        }
        Later::Choose(film) => {
            let Some((now, name)) = with(|a| {
                let beside = a.desk.as_ref().and_then(|d| d.films[0].src.path.parent().map(Into::into));
                (beside.unwrap_or(a.set.folder.clone()), if film { a.t.video } else { a.t.media })
            }) else {
                return;
            };
            let kinds = if film { "*.mp4;*.mov;*.m4v" } else { "*.mp4;*.mov;*.m4v;*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif" };
            if let Some(p) = files::choose_file(hwnd, &now, name, kinds) {
                with(|a| a.take_in(vec![p]));
            }
        }
        Later::Move => unsafe {
            let _ = ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
        },
        Later::Exit => unsafe {
            // The recording is finished before the program goes.
            let e = with(|a| {
                if let Some(p) = a.desk.as_ref().and_then(|d| d.saving.as_ref()) {
                    p.stop.store(true, Ordering::Relaxed);
                }
                if let Some(c) = a.cook.take() {
                    c.close();
                }
                a.leave.store(true, Ordering::Relaxed);
                a.desk = None;
                a.close_panel();
                a.keep();
                let _ = ShowWindow(a.hwnd, SW_HIDE);
                a.tray = None;
                a.engine.take()
            });
            if let Some(Some(e)) = e {
                e.finish();
            }
            let _ = DestroyWindow(hwnd);
        },
    }
}

fn xy(l: LPARAM) -> (f32, f32) {
    ((l.0 & 0xffff) as i16 as f32, (l.0 >> 16 & 0xffff) as i16 as f32)
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut then = None;
    let mut done = true;
    match msg {
        WM_PAINT => {
            if with(App::paint).is_none() {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            with(|a| if wp.0 & 0xffff == 0 { a.away() } else { a.wake() });
            done = false;
        }
        WM_MOUSEMOVE => {
            with(|a| {
                let (x, y) = xy(lp);
                let p = (x / a.k, y / a.k);
                if a.pulled() {
                    return;
                }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                if a.asleep && GetForegroundWindow() == hwnd {
                    a.wake();
                }
                if let Some(d) = &mut a.desk {
                    let before = d.mouse.and_then(|m| d.hit(m.0, m.1));
                    d.moved(p.0, p.1);
                    if d.gripped().is_some() || before != d.hit(p.0, p.1) {
                        a.redraw();
                        a.timer();
                    }
                    return;
                }
                if let Some(Act::Slide(m)) = a.drag {
                    a.volume(m, p.0);
                }
                let before = a.ui.mouse.and_then(|m| a.ui.hit(m.0, m.1));
                a.ui.mouse = Some(p);
                if before != a.ui.hit(p.0, p.1) || a.ui.page == Page::Home {
                    a.redraw();
                }
            });
        }
        WM_MOUSELEAVE => {
            with(|a| {
                if let Some(d) = &mut a.desk {
                    if d.gripped().is_none() {
                        d.mouse = None;
                    }
                }
                a.ui.mouse = None;
                a.redraw();
            });
        }
        WM_LBUTTONDOWN => {
            with(|a| {
                let (x, y) = xy(lp);
                if let Some(e) = a.edge(x / a.k, y / a.k) {
                    let (mut r, mut p) = (RECT::default(), POINT::default());
                    let _ = (GetWindowRect(hwnd, &mut r), GetCursorPos(&mut p));
                    a.pull = Some((e, r, p));
                    SetCapture(hwnd);
                    return;
                }
                if let Some(d) = &mut a.desk {
                    let ask = d.down(x / a.k, y / a.k);
                    if d.gripped().is_some() {
                        SetCapture(hwnd);
                    }
                    then = ask.and_then(|k| a.ask(k));
                    a.redraw();
                    a.timer();
                    return;
                }
                let hit = a.ui.hit(x / a.k, y / a.k).map(|h| h.1);
                a.drag = hit;
                match hit {
                    Some(Act::Slide(m)) => {
                        SetCapture(hwnd);
                        a.volume(m, x / a.k);
                    }
                    Some(Act::Drag) if a.ui.pick.is_none() => then = Some(Later::Move),
                    _ => {}
                }
            });
        }
        WM_LBUTTONUP => {
            with(|a| {
                let (x, y) = xy(lp);
                if a.pull.take().is_some() {
                    let _ = ReleaseCapture();
                    let (w, h) = a.side();
                    a.set.desk = (w.round() as u32, h.round() as u32);
                    return a.keep();
                }
                if let Some(d) = &mut a.desk {
                    let _ = ReleaseCapture();
                    let ask = d.up(x / a.k, y / a.k, a.t);
                    then = ask.and_then(|k| a.ask(k));
                    a.redraw();
                    a.timer();
                    return;
                }
                let hit = a.ui.hit(x / a.k, y / a.k).map(|h| h.1);
                match a.drag.take() {
                    Some(Act::Slide(_)) => {
                        let _ = ReleaseCapture();
                        a.keep();
                    }
                    // The button counts only if it was pressed on the same thing.
                    d if d.is_some() && d == hit => match hit.unwrap() {
                        Act::Folder => then = Some(Later::Folder),
                        Act::EditOther => then = Some(Later::Choose(true)),
                        Act::Delete(n) => then = Some(Later::Delete(n)),
                        h => a.act(h),
                    },
                    _ => {}
                }
            });
        }
        WM_MOUSEWHEEL => {
            with(|a| {
                if let Some(d) = &mut a.desk {
                    d.wheel((wp.0 >> 16) as i16 as f32 / 120.0, wp.0 & 8 != 0);
                    return a.redraw();
                }
                if a.ui.pick.is_none() {
                    let d = (wp.0 >> 16) as i16 as f32 / 120.0;
                    let v = H - 134.0;
                    a.ui.scroll = (a.ui.scroll - d * 66.0).clamp(0.0, (a.ui.tall - v).max(0.0));
                    a.redraw();
                }
            });
        }
        WM_KEYDOWN if with(|a| a.desk.is_some()) == Some(true) => {
            if let Some((used, next)) = with(|a| a.desk_key(wp.0 as u16)) {
                (done, then) = (used, next);
            }
        }
        WM_CHAR => {
            with(|a| a.letter(wp.0 as u16));
        }
        WM_DROPFILES => {
            use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
            let d = HDROP(wp.0 as _);
            let n = DragQueryFileW(d, u32::MAX, None);
            let list = (0..n)
                .map(|i| {
                    let mut b = vec![0; DragQueryFileW(d, i, None) as usize + 1];
                    let n = DragQueryFileW(d, i, Some(&mut b)) as usize;
                    PathBuf::from(String::from_utf16_lossy(&b[..n]))
                })
                .collect();
            DragFinish(d);
            with(|a| a.take_in(list));
        }
        WM_PLAYER => {
            with(App::watch);
        }
        WM_STILL => {
            let (id, film, n, p) = *Box::from_raw(lp.0 as *mut Still);
            with(|a| {
                if let Some(d) = a.desk.as_mut().filter(|_| id == a.desks) {
                    d.put_still(film, n, p);
                    a.redraw();
                }
            });
        }
        WM_MADE => {
            let r = *Box::from_raw(lp.0 as *mut crate::error::Result<PathBuf>);
            with(|a| a.made(r));
        }
        WM_FOUND => {
            let f = *Box::from_raw(lp.0 as *mut Find);
            with(|a| a.read(f));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => done = with(|a| a.keydown(wp.0 as u16)).unwrap_or(false),
        WM_HOTKEY => {
            with(|a| a.hotkey(wp.0 as i32, lp.0 as u32 & 0xffff, lp.0 as i32 >> 16 & 0xffff));
        }
        WM_TIMER => {
            with(|a| match wp.0 {
                T_TICK => a.on_tick(),
                T_AHEAD => a.ahead(),
                T_AWAY => a.doze(),
                T_NOTICE => {
                    let _ = KillTimer(hwnd, T_NOTICE);
                    a.note = None;
                }
                T_SNACK => {
                    let _ = KillTimer(hwnd, T_SNACK);
                    a.ui.notice = None;
                    if let Some(d) = &mut a.desk {
                        d.notice = None;
                    }
                    a.redraw();
                }
                T_SAVED => {
                    let _ = KillTimer(hwnd, T_SAVED);
                    if let Some(r) = a.late.take() {
                        a.event(Event::Saved(r));
                    }
                }
                T_HELD if GetAsyncKeyState(a.held_key) >= 0 => {
                    let _ = KillTimer(hwnd, T_HELD);
                    a.held = None;
                }
                T_STATS => {
                    SetTimer(hwnd, T_STATS, 1000, None);
                    a.draw_stats();
                }
                T_UPDATE => {
                    a.looks += 1;
                    SetTimer(hwnd, T_UPDATE, LOOKS.get(a.looks).copied().unwrap_or(DAY), None);
                    a.look_for_update();
                }
                T_KEYS if a.ui.key.is_none() => a.bind(),
                _ => {}
            });
        }
        WM_EVENT => {
            let e = Box::from_raw(lp.0 as *mut Event);
            with(|a| a.event(*e));
        }
        WM_THUMB => {
            let (id, n, t) = *Box::from_raw(lp.0 as *mut Thumb);
            with(|a| {
                if id == a.list {
                    if let Some(c) = a.clips.get_mut(n) {
                        c.thumb = t;
                        if a.ui.page == Page::Files {
                            a.redraw();
                        }
                        if n < view::SHOWN {
                            a.draw_panel();
                        }
                    }
                }
            });
        }
        WM_LET_GO => {
            with(|a| a.let_go(wp.0 != 0));
        }
        WM_FRESH => {
            let u = (lp.0 != 0).then(|| *Box::from_raw(lp.0 as *mut Update));
            with(|a| {
                a.looks = LOOKS.len();
                SetTimer(hwnd, T_UPDATE, DAY, None);
                if let Some(u) = u {
                    a.found(u);
                }
            });
        }
        WM_PLACED => {
            let r = *Box::from_raw(lp.0 as *mut Result<PathBuf, String>);
            if with(|a| a.placed(r)) == Some(true) {
                then = Some(Later::Exit);
            }
        }
        WM_SHOW => {
            with(App::show);
        }
        shell::WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => {
                with(App::show);
            }
            WM_RBUTTONUP => then = Some(Later::Menu),
            _ => {}
        },
        WM_COMMAND => match wp.0 & 0xffff {
            shell::M_OPEN => {
                with(App::show);
            }
            shell::M_RECORD => {
                with(App::record);
            }
            shell::M_UPDATE => {
                with(App::update);
            }
            shell::M_EXIT => then = Some(Later::Exit),
            _ => {}
        },
        WM_CLOSE => {
            with(App::close);
        }
        // Windows shuts down: the file has to be complete before this returns.
        WM_ENDSESSION if wp.0 != 0 => {
            if let Some(Some(e)) = with(|a| a.engine.take()) {
                e.finish();
            }
        }
        WM_DISPLAYCHANGE => {
            with(|a| {
                a.look();
                a.spot = monitor();
                if a.veil.take().is_some() {
                    a.veil = Veil::new(a.spot.all, a.set.hide && a.st.recording);
                    if let Some((l, _)) = &a.panel {
                        l.raise();
                    }
                }
                a.badges(true);
                a.draw_stats();
                a.draw_panel();
                a.redraw();
            });
        }
        WM_DPICHANGED => {
            if with(|a| a.desk.is_some()) == Some(true) {
                with(App::reshape);
                return LRESULT(0);
            }
            with(|a| a.k = (wp.0 & 0xffff) as f32 / 96.0);
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            with(|a| a.redraw());
        }
        WM_SIZE => {
            with(|a| a.timer());
        }
        WM_SETCURSOR if lp.0 & 0xffff == HTCLIENT as isize => {
            let desk = with(|a| {
                let d = a.desk.as_ref()?;
                let slants = [IDC_SIZEWE, IDC_SIZENWSE, IDC_SIZENS, IDC_SIZENESW];
                if let Some(e) = d.mouse.filter(|_| d.gripped().is_none()).and_then(|m| a.edge(m.0, m.1)) {
                    return Some(match e {
                        (_, 0) => IDC_SIZEWE,
                        (0, _) => IDC_SIZENS,
                        (a, b) if a == b => IDC_SIZENWSE,
                        _ => IDC_SIZENESW,
                    });
                }
                let on = d.gripped().or_else(|| d.mouse.and_then(|m| d.hit(m.0, m.1)));
                Some(match on {
                    None | Some(Do::Empty | Do::Move | Do::Sheet | Do::Shut | Do::Lane) => IDC_ARROW,
                    Some(Do::Shift(n)) if !d.moves(n) => IDC_ARROW,
                    Some(Do::Shift(_)) => IDC_SIZEALL,
                    Some(Do::Left(_) | Do::Right(_) | Do::Begin(_) | Do::End(_)) => IDC_SIZEWE,
                    Some(Do::View(n)) if d.writes(n) => IDC_IBEAM,
                    Some(Do::View(_)) => IDC_SIZEALL,
                    Some(g @ (Do::Handle(_) | Do::Side(..))) => slants[d.slant(g)],
                    _ => IDC_HAND,
                })
            });
            if let Some(c) = desk.flatten().and_then(|c| LoadCursorW(None, c).ok()) {
                SetCursor(c);
                return LRESULT(1);
            }
            let hand = with(|a| {
                let m = a.ui.mouse?;
                a.ui.hit(m.0, m.1).filter(|h| h.1 != Act::Drag)
            });
            if let Ok(c) = LoadCursorW(None, if hand.flatten().is_some() { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(c);
            }
            return LRESULT(1);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => {
            if with(|a| a.taskbar == msg).unwrap_or(false) {
                with(|a| {
                    if let Some(t) = &a.tray {
                        t.show()
                    }
                });
            }
            done = false;
        }
    }
    if let Some(l) = then {
        later(hwnd, l);
    }
    if done {
        LRESULT(0)
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let (x, y) = xy(lp);
            with(|a| a.panel_mouse(x, y, msg == WM_LBUTTONUP));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn veil_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(wp.0 as _), &r, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            LRESULT(1)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            with(App::close_panel);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn layer_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// `show`: 0 not at all, 1 without coming to the front, 2 in front.
pub fn run(show: u32, auto: bool) -> windows::core::Result<()> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let inst = GetModuleHandleW(None)?;
        let icon = LoadIconW(inst, PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
        for (name, proc) in [(CLASS, main_proc as Proc), (w!("BobinaPanel"), panel_proc as Proc), (w!("BobinaVeil"), veil_proc as Proc), (w!("BobinaLayer"), layer_proc as Proc)] {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: inst.into(),
                hIcon: icon,
                hIconSm: icon,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..Default::default()
            });
        }
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("Bobina"),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            0, 0, 10, 10,
            None, None, inst, None,
        )?;
        let k = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((W * k).round() as i32, (H * k).round() as i32);
        let mut area = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut area as *mut _ as *mut _), Default::default())?;
        let (x, y) = ((area.left + area.right - w) / 2, (area.top + area.bottom - h) / 2);
        SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
        windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);

        let path = data_dir().join("settings.json");
        let set = Settings::load(&path);
        crate::capture::guard::ADDED.store(set.added, Ordering::Relaxed);
        let mut app = App {
            hwnd,
            t: text::pick(&set.lang),
            set,
            path,
            st: Status::default(),
            since: Instant::now(),
            ui: Ui::default(),
            fonts: Fonts::default(),
            pix: Pixmap::new(1, 1).unwrap(),
            k,
            clips: Vec::new(),
            list: 0,
            screens: Vec::new(),
            mics: Vec::new(),
            engine: None,
            controls: Arc::new(Controls::default()),
            stale: false,
            panel: None,
            veil: None,
            spot: Place::default(),
            opened: Instant::now(),
            note: None,
            badge: None,
            stats: None,
            cards: Vec::new(),
            fresh: None,
            ready: None,
            auto,
            quiet: false,
            looks: 0,
            below: 0,
            fade: None,
            beat: 0,
            held: None,
            held_key: 0,
            saving: Instant::now(),
            late: None,
            born: Instant::now(),
            tray: Some(Tray::new(hwnd, icon)),
            drag: None,
            desk: None,
            desks: 0,
            leave: Arc::new(AtomicBool::new(false)),
            asleep: false,
            drafts: Vec::new(),
            cook: None,
            cooked: None,
            opening: false,
            pull: None,
            full: None,
            head: None,
            half: None,
            spun: Instant::now(),
            taskbar: RegisterWindowMessageW(w!("TaskbarCreated")),
        };
        crate::replay::clean();
        let back = crate::storage::recover();
        app.apply_sound();
        app.look();
        app.bind();
        if app.set.autostart {
            shell::autostart(true); // the program may have been moved
        }
        if app.set.replay {
            app.sync_replay();
        }
        app.badges(false);
        app.sync_stats();
        SetTimer(hwnd, T_UPDATE, LOOKS[0], None);
        match show {
            0 => {}
            1 => {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            _ => {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        if back > 0 {
            app.say(app.t.recovered, false);
        }
        APP.with(|a| *a.borrow_mut() = Some(app));
        let _ = InvalidateRect(hwnd, None, false);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        APP.with(|a| a.borrow_mut().take());
        Ok(())
    }
}
