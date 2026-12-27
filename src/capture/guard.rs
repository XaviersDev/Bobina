//! Watches from the side whether all that a game shows arrives in the capture.

use super::display::{find_display, DisplayInfo};
use super::{enough, exclusive};
use crate::stats::Stats;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::UI::Magnification::{MagInitialize, MagSetFullscreenColorEffect, MagUninitialize, MAGCOLOREFFECT};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Between a screen in use and the thread that watches it.
#[derive(Default)]
pub struct News {
    /// How large the frames of the video came out, key frames aside.
    pub sizes: Mutex<Vec<u32>>,
    /// The capture has to be opened anew: 1 the best way there is, 2 with Desktop Duplication from now on.
    pub leave: AtomicU32,
    /// What Graphics Capture is used on, if it is, and whether that was for the way through the compositor.
    pub light: Mutex<Option<(DisplayInfo, bool)>>,
    end: AtomicBool,
}

pub struct Guard(pub Arc<News>);

impl Guard {
    pub fn new(fps: u32) -> Self {
        let news = Arc::new(News::default());
        // A single picture needs no guard.
        if fps > 0 {
            let n = news.clone();
            let _ = std::thread::Builder::new().name("guard".into()).spawn(move || watch(fps, &n));
        }
        Self(news)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.end.store(true, Ordering::Relaxed);
    }
}

const STEP: Duration = Duration::from_millis(300);

/// How many frames show something new. One that repeats the last image weighs next to nothing.
/// None if the picture as good as stands still.
fn fresh(mut sizes: Vec<u32>) -> Option<usize> {
    sizes.sort_unstable();
    let usual = *sizes.get(sizes.len() * 9 / 10)?;
    (usual > 4000).then(|| sizes.iter().filter(|s| **s > (usual / 8).max(600)).count())
}

/// Whether the video misses much of what is shown.
fn misses(got: f32, shown: f32, fps: u32) -> bool {
    got < shown.min(fps as f32) * 0.85 - 2.0
}

/// The way through the compositor while it is in use.
struct Trial {
    _through: Through,
    pid: u32,
    /// Fresh images a second before it.
    before: f32,
    seen: Vec<f32>,
    price: Price,
}

/// Watches what that way costs. As a rule it is as good as nothing. Should it ever hold a game up by more than half, it
/// is given up for a while.
struct Price {
    /// Images a second of the game when it had its own way to the screen.
    alone: f32,
    /// The most there was on this way.
    best: f32,
    low: u32,
    /// Not looked at again before this.
    next: Instant,
    pause: Duration,
}

impl Price {
    fn new(alone: f32, now: Instant) -> Self {
        // At first the game has to get used to it.
        Self { alone, best: 0.0, low: 0, next: now + Duration::from_secs(5), pause: Duration::from_secs(60) }
    }

    /// Whether the game has become so slow that it should be seen how fast it is alone.
    fn doubt(&mut self, shown: f32, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.best = self.best.max(shown);
        self.low = if shown < self.alone.max(self.best) * 0.5 { self.low + 1 } else { 0 };
        self.low >= 3
    }

    /// Whether alone it is so much faster that the way has to be given up. If not, it is slow by itself.
    fn dear(&mut self, with: f32, alone: f32, now: Instant) -> bool {
        (self.alone, self.best, self.low) = (alone, with, 0);
        self.next = now + self.pause;
        self.pause *= 2;
        alone > with * 1.6
    }
}

/// So long nothing goes through the compositor after that.
const REST: Duration = Duration::from_secs(90);

/// The program that was last found to need the way through the compositor.
static NEEDS: AtomicU32 = AtomicU32::new(0);
/// Images a second it showed without that.
static ALONE: AtomicU32 = AtomicU32::new(0);

/// Whether the frames that DLSS adds are wanted. On cards that show them past the compositor there is no way to them
/// that costs nothing: led through it, the screen changes about 60 times a second and the game waits for that.
pub static ADDED: AtomicBool = AtomicBool::new(false);

/// Whether that is the one in front.
pub fn needed() -> bool {
    let pid = front();
    ADDED.load(Ordering::Relaxed) && pid != 0 && pid == NEEDS.load(Ordering::Relaxed)
}

fn watch(fps: u32, news: &News) {
    let mut stats = None;
    let pid = front();
    let known = needed() && !exclusive();
    let mut rest = Instant::now();
    let mut trial = None;
    if known {
        let alone = f32::from_bits(ALONE.load(Ordering::Relaxed));
        trial = Through::new().map(|t| Trial { _through: t, pid, before: 0.0, seen: vec![0.0; 5], price: Price::new(alone, Instant::now()) });
    }
    // A program for which it was of no use.
    let mut never = (0, Instant::now());
    let (mut short, mut away) = (0, 0);
    // What the game showed at the last looks.
    let mut paces: Vec<f32> = Vec::new();
    for n in 1u32.. {
        std::thread::sleep(STEP);
        if news.end.load(Ordering::Relaxed) {
            return;
        }
        // Graphics Capture falls silent instead of failing.
        let light = news.light.lock().unwrap().clone();
        if let Some((was, through)) = &light {
            let same = |i: DisplayInfo| i.width == was.width && i.height == was.height && i.hmonitor == was.hmonitor && (*through || enough(&i, fps));
            if exclusive() || n % 10 == 0 && !find_display(&was.device_name).is_ok_and(same) {
                *news.light.lock().unwrap() = None;
                news.leave.fetch_max(1, Ordering::Relaxed);
                continue;
            }
        }
        // Once the game is left, everything goes back to how it was.
        if let Some(t) = &trial {
            away = if front() == t.pid { 0 } else { away + 1 };
            if away >= 4 {
                tracing::info!("the game is left");
                if let Some(t) = trial.take() {
                    t._through.end();
                }
            }
        }
        if !ADDED.load(Ordering::Relaxed) {
            if let Some(t) = trial.take() {
                t._through.end();
            }
            short = 0;
            news.sizes.lock().unwrap().clear();
            continue;
        }
        if n % 4 != 0 {
            continue;
        }
        let sizes = std::mem::take(&mut *news.sizes.lock().unwrap());
        // Without a full second of frames there is nothing to compare.
        let got = Some(sizes).filter(|s| s.len() as f32 > fps as f32 * 0.9).and_then(fresh).map(|n| n as f32 / (STEP.as_secs_f32() * 4.0));
        if let Some(t) = &mut trial {
            // The first look falls into the change itself.
            if t.seen.len() < 5 {
                t.seen.extend(got);
            } else {
                let Some(shown) = stats.get_or_insert_with(Stats::new).as_mut().and_then(|s| s.pace()) else { continue };
                paces.push(shown);
                if paces.len() > 3 {
                    paces.remove(0);
                }
                if !t.price.doubt(shown, Instant::now()) {
                    continue;
                }
                let with = paces.iter().sum::<f32>() / paces.len() as f32;
                let mut t = trial.take().unwrap();
                paces.clear();
                t._through.end();
                let Some(free) = alone(&mut stats) else { continue };
                if t.price.dear(with, free, Instant::now()) {
                    tracing::info!("the compositor costs too much: {with:.0} images a second with it, {free:.0} without");
                    rest = Instant::now() + REST;
                } else if front() == t.pid && !exclusive() {
                    tracing::info!("the game is slow by itself: {with:.0} images a second, {free:.0} without the compositor");
                    trial = Through::new().map(|n| Trial { _through: n, ..t });
                }
                continue;
            }
            if t.seen.len() == 5 {
                let after = t.seen[1..].iter().sum::<f32>() / 4.0;
                tracing::info!("{:.0} images a second before, {after:.0} now", t.before);
                // It costs nothing, so a little is enough.
                if after < t.before * 1.05 {
                    never = (t.pid, Instant::now() + REST);
                    known::set(t.pid, false);
                    if let Some(t) = trial.take() {
                        t._through.end();
                    }
                } else {
                    NEEDS.store(t.pid, Ordering::Relaxed);
                    known::set(t.pid, true);
                    ALONE.store(t.price.alone.to_bits(), Ordering::Relaxed);
                }
            }
            continue;
        }
        // What the program in front shows has to arrive, as far as the video wants it.
        let shown = stats.get_or_insert_with(Stats::new).as_mut().and_then(|s| s.pace());
        let (Some(got), Some(shown)) = (got, shown) else { continue };
        short = if misses(got, shown, fps) { short + 1 } else { 0 };
        let pid = front();
        // A game that needed it before does not have to show that twice.
        if short < 2 && !(short == 1 && known::has(pid)) || pid == never.0 && Instant::now() < never.1 || Instant::now() < rest {
            continue;
        }
        short = 0;
        tracing::info!("{got:.0} images a second of {shown:.0}");
        // The capture sees by itself that the way has changed.
        if !exclusive() {
            trial = Through::new().map(|t| Trial { _through: t, pid, before: got, seen: Vec::new(), price: Price::new(shown, Instant::now()) });
            away = 0;
        }
    }
}

/// Images a second of the program in front while it has its own way to the screen.
fn alone(stats: &mut Option<Option<Stats>>) -> Option<f32> {
    let s = stats.get_or_insert_with(Stats::new).as_mut()?;
    // The change itself does not count.
    std::thread::sleep(STEP * 2);
    s.pace();
    std::thread::sleep(STEP * 3);
    s.pace()
}

pub fn front() -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid
}

/// Leads everything on the screen through the compositor of Windows.
///
/// Images that DLSS puts in between go from the graphics card straight to the screen, and no way of capturing
/// sees them. A colour effect over the whole screen can only be drawn by the compositor, so then they all come by
/// there. The effect itself is too weak to change a single shade, and leaves the brightness of an HDR image alone.
pub struct Through;

/// Whether that is so now. The game shows nothing by itself then, as far as Windows counts.
pub static THROUGH: AtomicBool = AtomicBool::new(false);

fn effect(red: f32) -> bool {
    let mut m = MAGCOLOREFFECT::default();
    for i in 0..5 {
        m.transform[i * 6] = 1.0;
    }
    m.transform[0] = red;
    unsafe { MagSetFullscreenColorEffect(&m) }.as_bool()
}

/// Who wants it, and since when nobody does.
struct Wish {
    holders: u32,
    left: Option<Instant>,
    runs: bool,
}

static WISH: Mutex<Wish> = Mutex::new(Wish { holders: 0, left: None, runs: false });

/// Every change of the way makes a game stumble for seconds. A recording that ends is often followed by the next.
const LINGER: Duration = Duration::from_secs(4);

/// All of the effect belongs to one thread, which goes with it.
fn hold(tell: std::sync::mpsc::Sender<bool>) {
    let ok = unsafe { MagInitialize() }.as_bool() && effect(0.9999);
    tracing::info!("through the compositor: {ok}");
    THROUGH.store(ok, Ordering::Release);
    let _ = tell.send(ok);
    loop {
        {
            let mut w = WISH.lock().unwrap();
            if !ok || w.holders == 0 && w.left.is_none_or(|t| Instant::now() >= t) {
                THROUGH.store(false, Ordering::Release);
                effect(1.0);
                unsafe {
                    let _ = MagUninitialize();
                }
                w.runs = false;
                if ok {
                    tracing::info!("no longer through the compositor");
                }
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Through {
    pub fn new() -> Option<Self> {
        let told = {
            let mut w = WISH.lock().unwrap();
            w.holders += 1;
            if w.runs {
                return Some(Self);
            }
            w.runs = true;
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new().name("compositor".into()).spawn(move || hold(tx));
            rx
        };
        let t = Self;
        told.recv_timeout(Duration::from_secs(2)).unwrap_or(false).then_some(t)
    }

    /// Gives it up at once, not a while later.
    pub fn end(self) {
        drop(self);
        quit();
    }
}

impl Drop for Through {
    fn drop(&mut self) {
        let mut w = WISH.lock().unwrap();
        w.holders -= 1;
        w.left = Some(Instant::now() + LINGER);
    }
}

/// Waits until nothing goes through the compositor any more, unless somebody still wants it.
pub fn quit() {
    for _ in 0..50 {
        {
            let mut w = WISH.lock().unwrap();
            if !w.runs || w.holders > 0 {
                return;
            }
            w.left = None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The names of the games that needed the way through the compositor, so that the next recording has it at once.
mod known {
    use crate::settings::data_dir;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION};

    fn name(pid: u32) -> Option<String> {
        let (mut buf, mut n) = ([0u16; 1024], 1024);
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let r = QueryFullProcessImageNameW(p, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut n);
            let _ = CloseHandle(p);
            r.ok()?;
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
        path.rsplit('\\').next().map(Into::into)
    }

    fn list() -> Vec<String> {
        std::fs::read_to_string(data_dir().join("generated.txt")).unwrap_or_default().lines().map(Into::into).collect()
    }

    pub fn has(pid: u32) -> bool {
        name(pid).is_some_and(|n| list().contains(&n))
    }

    pub fn set(pid: u32, on: bool) {
        let Some(n) = name(pid) else { return };
        let mut l = list();
        if l.contains(&n) != on {
            l.retain(|o| *o != n);
            if on {
                l.push(n);
            }
            let _ = std::fs::write(data_dir().join("generated.txt"), l.join("\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_images_are_told_by_their_weight() {
        // 120 frames a second, of which every third shows something new.
        let v: Vec<u32> = (0..144).map(|n| if n % 3 == 0 { 30_000 + n * 50 } else { 180 }).collect();
        assert_eq!(fresh(v), Some(48));
        assert_eq!(fresh((0..144).map(|n| 25_000 + n * 10).collect()), Some(144));
        // A menu that stands still says nothing.
        assert_eq!(fresh(vec![200; 144]), None);
        assert_eq!(fresh(Vec::new()), None);
        assert!(misses(40.0, 90.0, 120) && misses(40.0, 90.0, 60));
        assert!(!misses(40.0, 40.0, 120) && !misses(58.0, 90.0, 60) && !misses(84.0, 90.0, 120));
    }
}

#[cfg(test)]
mod price {
    use super::*;

    fn looks(p: &mut Price, from: Instant, sec: u64, shown: f32) -> bool {
        (0..3).any(|n| p.doubt(shown, from + Duration::from_secs(sec + n)))
    }

    #[test]
    fn a_game_that_is_held_up_gets_its_own_way_back() {
        let t = Instant::now();
        let mut p = Price::new(110.0, t);
        // What the way costs as a rule.
        assert!(!looks(&mut p, t, 6, 85.0));
        assert!(looks(&mut p, t, 10, 48.0));
        assert!(p.dear(48.0, 110.0, t));
    }

    #[test]
    fn a_heavy_place_is_not_the_fault_of_the_way() {
        let t = Instant::now();
        let mut p = Price::new(110.0, t);
        assert!(looks(&mut p, t, 6, 54.0));
        assert!(!p.dear(54.0, 72.0, t + Duration::from_secs(9)));
        // It is measured by that from now on, and not at once again.
        assert!(!looks(&mut p, t, 20, 30.0));
        assert!(!looks(&mut p, t, 80, 58.0));
        assert!(looks(&mut p, t, 90, 30.0));
    }

    #[test]
    fn a_single_slow_moment_does_not_count() {
        let t = Instant::now();
        let mut p = Price::new(100.0, t);
        let at = |n| t + Duration::from_secs(n);
        assert!(!p.doubt(40.0, at(6)) && !p.doubt(40.0, at(7)) && !p.doubt(80.0, at(8)) && !p.doubt(40.0, at(9)));
    }
}
