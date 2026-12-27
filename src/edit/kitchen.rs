//! Makes ahead what a film will need, while it is still being cut. By the time it is saved, mostly all of it lies
//! ready and only has to be put together.

use super::cut::Part;
use super::look::Mark;
use super::render::{self, Maker};
use super::source::Source;
use super::write::{self, Film, Make, Piece, Progress, Shot, Spoken};
use crate::encoder::EncodedPacket;
use crate::error::{Error, Result};
use crate::gfx::Fonts;
use crossbeam_channel::{unbounded, RecvTimeoutError, Sender};
use std::collections::HashMap;
use std::fs::File;
use std::ops::Range;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// More than this is not kept on the disk.
const MOST: u64 = 6 << 30;
/// And this much stays free.
const FREE_MB: u64 = 8 << 10;

/// A film as it stands at the moment.
#[derive(Clone)]
pub struct Order {
    pub films: Vec<Arc<Source>>,
    pub pieces: Vec<Piece>,
    pub marks: Vec<Mark>,
    pub side: (u32, u32),
    pub card: String,
}

impl Order {
    fn over(&self) -> Vec<Range<f64>> {
        self.marks.iter().map(|m| m.time.clone()).collect()
    }
}

/// A stretch of frames that is ready.
struct Dish {
    header: Arc<Vec<u8>>,
    /// Place on the disk, length, and whether it is a whole picture.
    frames: Vec<(u64, u32, bool)>,
}

#[derive(Default)]
struct Kitchen {
    order: Option<Order>,
    fonts: Fonts,
    maker: Option<Maker>,
    done: HashMap<String, Dish>,
    disk: Option<File>,
    at: u64,
    spoken: HashMap<PathBuf, Spoken>,
    header: Vec<u8>,
    /// Nobody waits for the frames yet, they only have to be there later.
    ahead: bool,
    pause: Arc<AtomicBool>,
    turn: Arc<AtomicU64>,
    mine: u64,
}

/// Where a film may be taken apart, so that a change at one place leaves the rest as it is.
fn stretches(s: &Source, want: &Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut keys = s.keys.iter().map(|k| *k as usize).peekable();
    while from < want.end {
        while keys.peek().is_some_and(|k| *k < from + 90) {
            keys.next();
        }
        // Without a whole picture for long, one is made where there was none.
        let to = keys.peek().copied().unwrap_or(usize::MAX).min(from + 400).min(s.frames());
        let part = from.max(want.start)..to.min(want.end);
        if !part.is_empty() {
            out.push(part);
        }
        if to <= from {
            break;
        }
        from = to;
    }
    out
}

impl Kitchen {
    fn take(&mut self, o: Order) {
        let same = self.order.as_ref().is_some_and(|p| p.side == o.side && Arc::ptr_eq(&p.films[p.pieces[0].src], &o.films[o.pieces[0].src]) && p.films.len() == o.films.len());
        if !same {
            self.maker = None;
        }
        self.order = Some(o);
        if let Some(m) = &mut self.maker {
            let marks = &self.order.as_ref().unwrap().marks;
            if let Err(e) = m.lay(marks, &mut self.fonts) {
                tracing::warn!("{e}");
                self.maker = None;
            }
        }
    }

    fn maker(&mut self) -> Result<&mut Maker> {
        if self.maker.is_none() {
            let o = self.order.as_ref().ok_or_else(|| Error::Mux("empty".into()))?;
            let like = &o.films[o.pieces[0].src];
            let rate = o.films.iter().map(|f| f.rate()).max().unwrap_or(0);
            let mut m = Maker::new(&o.card, like, o.side, rate)?;
            m.lay(&o.marks, &mut self.fonts)?;
            self.maker = Some(m);
        }
        Ok(self.maker.as_mut().unwrap())
    }

    /// Everything that makes these frames look the way they do.
    fn name(&self, shot: &Shot, part: &Range<usize>) -> String {
        let s = shot.s;
        let o = self.order.as_ref().unwrap();
        let time = |f: usize| s.seconds(f) - s.seconds(shot.frames.start) + shot.begin;
        let mut out = format!("{}|{part:?}|{:?}|{:?}|{}", s.path.display(), shot.place, o.side, shot.long);
        for m in &o.marks {
            let on = |f: &usize| time(*f) >= m.time.start - 1e-6 && time(*f) < m.time.end - 1e-6;
            if let Some(a) = part.clone().find(on) {
                let n = (a..part.end).take_while(on).count();
                out += &format!("|{} {} {n}", m.name(), a - part.start);
            }
        }
        out
    }

    fn store(&mut self) -> Option<&File> {
        if self.disk.is_none() {
            let p = std::env::temp_dir().join(format!("bobina-{}-{:p}.tmp", std::process::id(), self));
            // It vanishes with the program, however that ends.
            self.disk = File::options().read(true).write(true).create(true).truncate(true).attributes(0x100).custom_flags(0x0400_0000).open(p).ok();
        }
        self.disk.as_ref().filter(|_| self.at < MOST)
    }

    fn waits(&self) -> Result<()> {
        while self.ahead {
            if self.turn.load(Ordering::Relaxed) != self.mine {
                return Err(Error::Stopped);
            }
            // What is seen goes first.
            if !self.pause.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Makes all that this film needs.
    fn prepare(&mut self) -> Result<()> {
        let o = self.order.clone().unwrap();
        let over = o.over();
        let film = Film { films: &o.films, pieces: &o.pieces, drawn: &over, side: o.side };
        for s in write::foreign(&film) {
            self.waits()?;
            self.sound(&o.films[s])?;
        }
        for p in write::parts(&film) {
            if let Part::Make(f) = p.part {
                let s = &o.films[p.src];
                self.frames(&Shot { s, begin: s.seconds(f.start) + p.shift, frames: f, place: p.place, long: p.long }, &mut |_| Ok(()))?;
            }
        }
        Ok(())
    }
}

impl Make for Kitchen {
    fn frames(&mut self, shot: &Shot, each: &mut dyn FnMut(EncodedPacket) -> Result<()>) -> Result<()> {
        let list = stretches(shot.s, &shot.frames);
        let names: Vec<String> = list.iter().map(|p| self.name(shot, p)).collect();
        let mut i = 0;
        while i < list.len() {
            if let Some(d) = self.done.get(&names[i]) {
                self.header = d.header.to_vec();
                if !self.ahead {
                    // They lie one behind the other.
                    let (from, end) = (d.frames[0].0, d.frames.last().map_or(0, |f| f.0 + f.1 as u64));
                    let mut all = vec![0; (end - from) as usize];
                    self.disk.as_ref().ok_or(Error::Stopped)?.seek_read(&mut all, from)?;
                    for (at, n, key) in &d.frames {
                        let at = (at - from) as usize;
                        each(EncodedPacket { data: all[at..at + *n as usize].to_vec(), pts_100ns: 0, is_keyframe: *key })?;
                    }
                }
                i += 1;
                continue;
            }
            let end = (i..list.len()).find(|n| self.done.contains_key(&names[*n])).unwrap_or(list.len());
            self.maker()?;
            let keep = self.store().is_some();
            let mut maker = self.maker.take().unwrap();
            let run = Shot { frames: list[i].start..list[end - 1].end, begin: shot.s.seconds(list[i].start) - shot.s.seconds(shot.frames.start) + shot.begin, ..*shot };
            let starts: Vec<usize> = list[i..end].iter().map(|p| p.start).collect();
            let header = Arc::new(maker.header(shot.long)?);
            let (mut now, mut n) = (i, list[i].start);
            let mut dish = Vec::new();
            let r = maker.frames(&run, &starts, &mut |p| {
                self.waits()?;
                if keep && now < end {
                    let f = self.disk.as_ref().unwrap();
                    f.seek_write(&p.data, self.at)?;
                    dish.push((self.at, p.data.len() as u32, p.is_keyframe));
                    self.at += p.data.len() as u64;
                }
                n += 1;
                if now < end && n == list[now].end {
                    if keep {
                        self.done.insert(names[now].clone(), Dish { header: header.clone(), frames: std::mem::take(&mut dish) });
                    }
                    now += 1;
                }
                each(p)
            });
            self.header = header.to_vec();
            // After an error it is not known what the card still holds.
            if r.is_ok() || matches!(r, Err(Error::Stopped)) && maker.rest().is_ok() {
                self.maker = Some(maker);
            }
            r?;
            i = end;
        }
        Ok(())
    }

    fn header(&self) -> Vec<u8> {
        self.header.clone()
    }

    fn sound(&mut self, s: &Source) -> Result<Spoken> {
        if let Some(v) = self.spoken.get(&s.path) {
            return Ok(v.clone());
        }
        let v: Spoken = Arc::new(render::sound(s, &mut || self.waits())?);
        self.spoken.insert(s.path.clone(), v.clone());
        Ok(v)
    }
}

/// Moves the ends of a piece to where nothing has to be made anew. It gets longer by a second at most.
fn loosen(films: &[Arc<Source>], p: &Piece) -> Piece {
    let s = &films[p.src];
    let key = |n: &usize| s.video.samples[s.shown[*n] as usize].clean && s.video.samples[s.shown[*n] as usize].key;
    let start = (0..=p.frames.start).rev().find(key).unwrap_or(0);
    let parts = super::cut::plan(s, start..p.frames.end, &[]);
    let end = parts.iter().filter(|p| matches!(p, Part::Copy { .. })).map(|p| p.frames().end).max();
    Piece { frames: start..end.unwrap_or(p.frames.end), ..p.clone() }
}

fn save(k: &mut Kitchen, to: &std::path::Path, state: &Progress) -> Result<()> {
    let o = k.order.clone().unwrap();
    let part = to.with_extension("part");
    let over = o.over();
    let film = Film { films: &o.films, pieces: &o.pieces, drawn: &over, side: o.side };
    let mut r = write::write(&film, &part, Some(k), state);
    if let (Err(e @ (Error::Driver(_) | Error::CodecUnsupported(_) | Error::Nvenc { .. } | Error::Win32(_))), true) = (&r, o.marks.is_empty() && write::copyable(&film)) {
        // Windows may lack the decoder for HEVC or AV1. A cut at whole pictures needs none.
        tracing::warn!("{e}; cutting at whole pictures");
        let pieces: Vec<Piece> = o.pieces.iter().map(|p| loosen(&o.films, p)).collect();
        r = write::write(&Film { pieces: &pieces, ..film }, &part, None, state);
    }
    let r = r.and_then(|_| std::fs::rename(&part, to).map_err(Error::from));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

type Told = Box<dyn FnOnce(Result<PathBuf>) + Send>;

enum Job {
    Ahead(u64, Order),
    Save(Order, PathBuf, Arc<Progress>, Told),
    Rest,
}

/// The thread that does it.
pub struct Cook {
    tx: Option<Sender<Job>>,
    turn: Arc<AtomicU64>,
    /// While this is set, nothing is made ahead.
    pub pause: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Default for Cook {
    fn default() -> Self {
        let (tx, rx) = unbounded::<Job>();
        let (turn, pause) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (t, p) = (turn.clone(), pause.clone());
        let thread = std::thread::spawn(move || {
            let mut k = Kitchen { turn: t, pause: p, ..Default::default() };
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            loop {
                match rx.recv_timeout(Duration::from_secs(20)) {
                    Ok(Job::Ahead(n, o)) => {
                        if k.turn.load(Ordering::Relaxed) != n || crate::storage::free_mb(&std::env::temp_dir()) < FREE_MB {
                            continue;
                        }
                        (k.ahead, k.mine) = (true, n);
                        k.take(o);
                        let from = std::time::Instant::now();
                        match k.prepare() {
                            Ok(()) => tracing::info!("ready ahead in {:?}, {} MB kept", from.elapsed(), k.at >> 20),
                            Err(Error::Stopped) => {}
                            Err(e) => tracing::warn!("nothing ahead: {e}"),
                        }
                    }
                    Ok(Job::Save(o, to, state, tell)) => {
                        k.ahead = false;
                        let from = std::time::Instant::now();
                        let (pieces, marks) = (o.pieces.len(), o.marks.len());
                        k.take(o);
                        let r = save(&mut k, &to, &state).map(|_| to);
                        tracing::info!("{pieces} pieces, {marks} marks: {r:?} in {:?}", from.elapsed());
                        tell(r);
                    }
                    // Not to hold the card's memory for nothing.
                    Ok(Job::Rest) | Err(RecvTimeoutError::Timeout) => k.maker = None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self { tx: Some(tx), turn, pause, thread: Some(thread) }
    }
}

impl Cook {
    fn send(&self, j: Job) {
        if let Some(t) = &self.tx {
            let _ = t.send(j);
        }
    }

    /// The film has changed: what was begun for the last one is given up.
    pub fn ahead(&self, o: Order) {
        let n = self.turn.fetch_add(1, Ordering::Relaxed) + 1;
        self.send(Job::Ahead(n, o));
    }

    /// Lets go of the card until there is something to do again.
    pub fn rest(&self) {
        self.stop();
        self.send(Job::Rest);
    }

    pub fn stop(&self) {
        self.turn.fetch_add(1, Ordering::Relaxed);
    }

    pub fn save(&self, o: Order, to: PathBuf, state: Arc<Progress>, tell: Told) {
        self.stop();
        self.send(Job::Save(o, to, state, tell));
    }

    /// Waits until the last work has ended.
    pub fn close(mut self) {
        self.stop();
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Cook {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::cut::tests::film;

    #[test]
    fn a_change_at_one_end_leaves_the_rest() {
        let order: Vec<i64> = (0..1200).collect();
        let s = film(&order, &[0, 60, 120, 180, 240, 300]);
        let all = stretches(&s, &(0..1200));
        assert_eq!(all[..3], [0..120, 120..240, 240..640]);
        assert_eq!((all[0].start, all.last().unwrap().end), (0, 1200));
        assert!(all.windows(2).all(|w| w[0].end == w[1].start));
        let some = stretches(&s, &(130..700));
        assert_eq!(some, [130..240, 240..640, 640..700]);
    }
}
