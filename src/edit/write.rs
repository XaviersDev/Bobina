//! Puts a film together from pieces of others and writes it.

use super::cut::{self, Part};
use super::source::{starts, with_lengths, Source};
use crate::encoder::EncodedPacket;
use crate::error::{Error, Result};
use crate::settings::Codec;
use crate::storage::mp4::{build_index, config_box, head, OutTrack, SampleEntry};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// How a film lies in the picture: 1 is as large as it can be without losing an edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub zoom: f32,
    /// How far its middle is from that of the picture, as parts of the width and the height.
    pub x: f32,
    pub y: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self { zoom: 1.0, x: 0.0, y: 0.0 }
    }
}

impl Place {
    /// Left, top, width and height of a film of `from` points in a picture of `to`.
    pub fn rect(&self, from: (u32, u32), to: (f32, f32)) -> [f32; 4] {
        let k = (to.0 / from.0 as f32).min(to.1 / from.1 as f32) * self.zoom;
        let (w, h) = (from.0 as f32 * k, from.1 as f32 * k);
        [(to.0 - w) / 2.0 + self.x * to.0, (to.1 - h) / 2.0 + self.y * to.1, w, h]
    }

    /// The zoom at which nothing of the picture stays empty.
    pub fn full(from: (u32, u32), to: (u32, u32)) -> f32 {
        let (a, b) = (to.0 as f32 / from.0 as f32, to.1 as f32 / from.1 as f32);
        a.max(b) / a.min(b)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Piece {
    pub src: usize,
    pub frames: Range<usize>,
    pub place: Place,
}

/// What is to be written.
#[derive(Clone, Copy)]
pub struct Film<'a> {
    pub films: &'a [Arc<Source>],
    pub pieces: &'a [Piece],
    /// The times, in seconds, at which something lies over the picture.
    pub drawn: &'a [Range<f64>],
    pub side: (u32, u32),
}

/// Frames that have to be made.
#[derive(Clone)]
pub struct Shot<'a> {
    pub s: &'a Source,
    pub frames: Range<usize>,
    /// When the first one comes in the new film, in seconds.
    pub begin: f64,
    pub place: Place,
    /// Many of them, and nothing of the same film beside them.
    pub long: bool,
}

/// A whole track of sound as AAC frames of 1024 samples, 48 000 a second, in two channels.
pub type Spoken = Arc<Vec<Vec<u8>>>;

/// How far the work is, seen from outside, and a way to end it early.
#[derive(Default)]
pub struct Progress {
    /// In thousandths.
    pub done: AtomicU32,
    pub stop: AtomicBool,
}

/// Codes frames and sounds anew.
pub trait Make {
    /// Hands over the coded frames in order, the first of them a whole picture.
    fn frames(&mut self, shot: &Shot, each: &mut dyn FnMut(EncodedPacket) -> Result<()>) -> Result<()>;
    /// Parameter sets of what was made last.
    fn header(&self) -> Vec<u8>;
    /// The sound of a film in the one form that fits to that of all others.
    fn sound(&mut self, s: &Source) -> Result<Spoken>;
}

/// The settings of the sound that is made here.
const PLAIN: [u8; 2] = [0x11, 0x90];

/// Two channels of silence in AAC.
const SILENCE: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];
const BLOCK: usize = 8 << 20;

enum Bytes {
    /// A place in a source.
    There(usize, u64, u32),
    Quiet,
    /// A frame of a track that was made.
    Made(Spoken, usize),
}

struct Unit {
    bytes: Bytes,
    len: u32,
}

/// The settings inside an AAC description, or nothing for other codings.
fn aac(entry: &[u8]) -> Option<&[u8]> {
    let at = entry.windows(4).position(|w| w == b"esds")? + 8;
    let d = &entry[at..];
    // Tags with a length that may take up to four bytes.
    let mut i = 0;
    while i < d.len() {
        let tag = d[i];
        i += 1;
        let mut n = 0usize;
        loop {
            let b = *d.get(i)?;
            i += 1;
            n = n << 7 | (b & 127) as usize;
            if b & 128 == 0 {
                break;
            }
        }
        match tag {
            3 => i += 3,
            4 => i += 13,
            5 => return d.get(i..i + n),
            _ => i += n,
        }
    }
    None
}

/// Two channels of the common kind of AAC, 48 000 or 44 100 a second.
fn ordinary(entry: &[u8]) -> bool {
    aac(entry).is_some_and(|a| a.len() >= 2 && a[0] >> 3 == 2 && a[1] >> 3 & 15 == 2)
}

/// A track of sound to pick from: the film's own, or one that was made of it.
enum Voice<'a> {
    Own(&'a super::source::Track),
    Made(Spoken),
    None,
}

impl Voice<'_> {
    fn count(&self) -> usize {
        match self {
            Self::Own(t) => t.samples.len(),
            Self::Made(v) => v.len(),
            Self::None => 0,
        }
    }

    /// When a frame begins, in units of the track.
    fn at(&self, n: usize) -> i64 {
        match self {
            Self::Own(t) => t.samples.get(n).map_or_else(|| t.samples.last().map_or(0, |l| l.pts + t.last as i64), |s| s.pts),
            _ => n as i64 * 1024,
        }
    }

    fn bytes(&self, src: usize, n: usize) -> Bytes {
        match self {
            Self::Own(t) => Bytes::There(src, t.samples[n].at, t.samples[n].size),
            Self::Made(v) => Bytes::Made(v.clone(), n),
            Self::None => Bytes::Quiet,
        }
    }
}

/// The sound of one track for the whole film, picked so that it never drifts from the picture. `quiet` says that
/// silence can be put between.
fn gather(film: &Film, voices: &[Voice], scale: u32, quiet: bool) -> (Vec<Unit>, u64) {
    let mut out: Vec<Unit> = Vec::new();
    let (mut now, mut begin, mut late) = (0i64, 0.0f64, 0u64);
    let wait = |out: &mut Vec<Unit>, now: &mut i64, late: &mut u64, gap: i64| {
        if gap <= 0 {
        } else if quiet {
            for _ in 0..(gap + 512) / 1024 {
                out.push(Unit { bytes: Bytes::Quiet, len: 1024 });
                *now += 1024;
            }
        } else {
            match out.last_mut() {
                Some(l) => l.len += gap as u32,
                None => *late += gap as u64,
            }
            *now += gap;
        }
    };
    for p in film.pieces {
        let s = &film.films[p.src];
        let (from, to) = (s.seconds(p.frames.start), s.seconds(p.frames.end));
        let end = ((begin + to - from) * scale as f64).round() as i64;
        // Where the source has to be so that it lies under the picture.
        let ahead = ((from - begin) * scale as f64).round() as i64;
        let v = &voices[p.src];
        let len = |n: usize| (v.at(n + 1) - v.at(n)).max(1);
        // The first frame that begins at this moment or later.
        let (mut n, mut high) = (0, v.count());
        while n < high {
            let mid = (n + high) / 2;
            if v.at(mid) < now + ahead { n = mid + 1 } else { high = mid }
        }
        if n > 0 && now + ahead - v.at(n - 1) <= len(n - 1) / 2 {
            n -= 1;
        }
        if n < v.count() {
            let gap = (v.at(n) - ahead).min(end) - now;
            wait(&mut out, &mut now, &mut late, if gap > len(n) / 2 { gap } else { 0 });
        }
        while n < v.count() && now + len(n) / 2 <= end {
            out.push(Unit { bytes: v.bytes(p.src, n), len: len(n) as u32 });
            now += len(n);
            n += 1;
        }
        let gap = end - now - 512;
        wait(&mut out, &mut now, &mut late, gap);
        begin += to - from;
    }
    (out, late)
}

/// Whether the sound of a film is of the form that is made here.
fn plain(s: &Source) -> bool {
    s.sound.first().is_some_and(|t| t.scale == 48_000 && aac(&t.entry).is_some_and(|a| a.starts_with(&PLAIN)))
}

/// The films whose sound has to be made anew, as it does not fit to that of the others.
pub fn foreign(f: &Film) -> Vec<usize> {
    let mut used: Vec<usize> = f.pieces.iter().map(|p| p.src).collect();
    used.sort();
    used.dedup();
    used.retain(|n| !f.films[*n].sound.is_empty());
    let kind = |n: usize| f.films[n].sound.iter().map(|t| (aac(&t.entry), t.scale, ordinary(&t.entry))).collect::<Vec<_>>();
    if used.len() < 2 || used.iter().all(|n| kind(*n) == kind(used[0]) && kind(*n).iter().all(|k| k.2)) {
        return Vec::new();
    }
    used.retain(|n| !plain(&f.films[*n]));
    used
}

struct Out<'a> {
    file: File,
    at: u64,
    inputs: Vec<File>,
    films: &'a [Arc<Source>],
    /// What was copied in one go: source, place there, place here, length.
    whole: (usize, u64, u64, u64),
    buf: Vec<u8>,
    state: &'a Progress,
    /// Bytes or frames that make up the work, and those done.
    all: u64,
    done: u64,
}

impl Out<'_> {
    fn step(&mut self, n: u64) -> Result<()> {
        self.done += n;
        self.state.done.store((self.done * 1000 / self.all.max(1)).min(999) as u32, Ordering::Relaxed);
        if self.state.stop.load(Ordering::Relaxed) { Err(Error::Stopped) } else { Ok(()) }
    }

    fn put(&mut self, d: &[u8]) -> Result<u64> {
        self.file.write_all(d)?;
        self.at += d.len() as u64;
        Ok(self.at - d.len() as u64)
    }

    fn copy(&mut self, src: usize, from: u64, len: u64) -> Result<u64> {
        let begin = self.at;
        let mut buf = std::mem::take(&mut self.buf);
        buf.resize(BLOCK, 0);
        self.inputs[src].seek(SeekFrom::Start(from))?;
        let mut left = len;
        while left > 0 {
            let n = left.min(BLOCK as u64) as usize;
            self.inputs[src].read_exact(&mut buf[..n])?;
            self.put(&buf[..n])?;
            self.step(n as u64)?;
            left -= n as u64;
        }
        self.buf = buf;
        Ok(begin)
    }

    /// The place of something from a source: where it already lies, or after bringing it over.
    fn bring(&mut self, src: usize, at: u64, size: u32) -> Result<u64> {
        let (s, from, to, n) = self.whole;
        if s == src && at >= from && at + size as u64 <= from + n {
            return Ok(to + at - from);
        }
        self.copy(src, at, size as u64)
    }
}

struct Frame {
    at: u64,
    size: u32,
    pts: i64,
    key: bool,
}

/// Whether frames of one source can stand beside those of the other without being made anew.
pub fn alike(a: &Source, b: &Source) -> bool {
    let depth = |s: &Source| if s.codec == Codec::H264 { 0 } else { crate::storage::ten_bits(s.codec, &s.header) as u8 };
    a.codec == b.codec && (a.w, a.h) == (b.w, b.h) && depth(a) == depth(b) && a.prefix == b.prefix
}

/// Whether every piece can be taken over as it is, but for the cuts.
pub fn copyable(f: &Film) -> bool {
    let first = &f.films[f.pieces[0].src];
    f.side == (first.w, first.h) && f.pieces.iter().all(|p| alike(first, &f.films[p.src]) && p.place == Place::default())
}

pub struct Bit {
    pub src: usize,
    pub part: Part,
    /// What has to be added to a time of the source.
    pub shift: f64,
    pub place: Place,
    pub long: bool,
}

/// What is copied and what is made.
pub fn parts(f: &Film) -> Vec<Bit> {
    let mut out = Vec::new();
    let first = &f.films[f.pieces[0].src];
    let mut begin = 0.0;
    for p in f.pieces {
        let s = &f.films[p.src];
        let t0 = s.seconds(p.frames.start);
        let own = f.side == (first.w, first.h) && alike(first, s) && p.place == Place::default();
        let over: Vec<Range<usize>> = if own {
            // The first frame that comes at a time or behind it.
            let place = |t: f64| {
                let (mut a, mut b) = (p.frames.start, p.frames.end);
                while a < b {
                    let m = (a + b) / 2;
                    if s.seconds(m) - t0 + begin < t - 1e-6 { a = m + 1 } else { b = m }
                }
                a
            };
            f.drawn.iter().map(|d| place(d.start)..place(d.end)).collect()
        } else {
            vec![p.frames.clone()]
        };
        for part in cut::plan(s, p.frames.clone(), &over) {
            let long = !own || part.frames().len() > 600;
            out.push(Bit { src: p.src, part, shift: begin - t0, place: p.place, long });
        }
        begin += s.seconds(p.frames.end) - t0;
    }
    out
}

pub fn write(film: &Film, to: &Path, mut make: Option<&mut dyn Make>, state: &Progress) -> Result<()> {
    let Film { films, pieces, .. } = *film;
    let first = &films[pieces.first().ok_or_else(|| Error::Mux("empty".into()))?.src];
    let same = pieces.iter().all(|p| films[p.src].video.scale == first.video.scale);
    let scale = if same { first.video.scale } else { 90_000 };
    let parts = parts(film);
    if make.is_none() && parts.iter().any(|p| matches!(p.part, Part::Make(_))) {
        return Err(Error::CodecUnsupported(first.codec.label()));
    }

    // The sound: copied if all of it is of one kind.
    let strange = foreign(film);
    let mut made = std::collections::HashMap::new();
    for n in &strange {
        let m = make.as_deref_mut().ok_or(Error::CodecUnsupported("AAC"))?;
        made.insert(*n, m.sound(&films[*n])?);
    }
    let used = |n: usize| pieces.iter().any(|p| p.src == n);
    let count = (0..films.len()).filter(|n| used(*n) && !strange.contains(n)).map(|n| films[n].sound.len()).max().unwrap_or(0);
    let mut sound = Vec::new();
    for t in 0..count.max(!strange.is_empty() as usize) {
        let model = (0..films.len()).filter(|n| used(*n) && !strange.contains(n)).find_map(|n| films[n].sound.get(t));
        let voices: Vec<Voice> = films.iter().enumerate().map(|(n, f)| match (made.get(&n), f.sound.get(t)) {
            (Some(v), _) if t == 0 => Voice::Made(v.clone()),
            (None, Some(x)) => Voice::Own(x),
            _ => Voice::None,
        }).collect();
        let (rate, entry, name) = match model {
            Some(m) => (m.scale, m.entry.clone(), m.name.clone()),
            None => (48_000, crate::storage::mp4::audio_entry(&PLAIN), "Audio".into()),
        };
        let quiet = ordinary(&entry);
        let (units, late) = gather(film, &voices, rate, quiet);
        sound.push((OutTrack { scale: rate, entry, name, late, ..Default::default() }, units));
    }

    let mut file = File::create(to)?;
    let begin = head(&mut file, first.codec)?;
    let weight = |b: &Bit| match &b.part {
        Part::Copy { samples, .. } => films[b.src].video.samples[samples.clone()].iter().map(|s| s.size as u64).sum::<u64>(),
        // A frame that is made takes as long as about so many bytes that are copied.
        Part::Make(f) => f.len() as u64 * MADE,
    };
    let mut out = Out {
        file,
        at: begin + 16,
        inputs: films.iter().map(|f| File::open(&f.path)).collect::<std::io::Result<_>>()?,
        films,
        whole: (usize::MAX, 0, 0, 0),
        buf: Vec::new(),
        state,
        all: parts.iter().map(weight).sum(),
        done: 0,
    };

    let mut frames: Vec<Frame> = Vec::new();
    // How much of each track of sound is written: units, and their length.
    let mut heard = vec![(0usize, 0u64); sound.len()];
    let mut listen = |out: &mut Out, sound: &mut Vec<(OutTrack, Vec<Unit>)>, until: f64| -> Result<()> {
        for ((t, units), (n, len)) in sound.iter_mut().zip(&mut heard) {
            while *n < units.len() && (*len as f64) < until * t.scale as f64 {
                let u = &units[*n];
                let (at, size) = match &u.bytes {
                    Bytes::There(s, at, size) => (out.bring(*s, *at, *size)?, *size),
                    Bytes::Quiet => (out.put(&SILENCE)?, SILENCE.len() as u32),
                    Bytes::Made(v, n) => (out.put(&v[*n])?, v[*n].len() as u32),
                };
                t.samples.push(SampleEntry { offset: at, size, duration: u.len, is_sync: true });
                *n += 1;
                *len += u.len as u64;
            }
        }
        Ok(())
    };
    // The parameter sets a player goes by at the moment.
    let mut sets = first.header.clone();
    for Bit { src, part, shift, place, long } in &parts {
        let s = &out.films[*src];
        let tick = |f: usize| ((s.seconds(f) + shift) * scale as f64).round() as i64;
        match part {
            Part::Copy { samples, frames: shown } => {
                let list: Vec<usize> = cut::kept(s, samples, shown).collect();
                let of = |n: &usize| s.video.samples[*n];
                let low = list.iter().map(|n| of(n).at).min().unwrap_or(0);
                let high = list.iter().map(|n| of(n).at + of(n).size as u64).max().unwrap_or(0);
                let own: u64 = list.iter().map(|n| of(n).size as u64).sum();
                // Sound lies in between and comes along. Something else there would only fill the disk.
                let near = high - low <= own + own / 5 + (1 << 20);
                if near {
                    let here = out.copy(*src, low, high - low)?;
                    out.whole = (*src, low, here, high - low);
                }
                for (i, n) in list.iter().enumerate() {
                    let v = of(n);
                    let (mut at, mut size) = (0, v.size);
                    let first = i == 0 && !frames.is_empty();
                    let open = first && s.codec == Codec::Hevc && s.mixed();
                    let mut whole = if i == 0 && (sets != s.header || open || s.codec == Codec::Av1) { Some(s.read(&mut out.inputs[*src], *n)?) } else { None };
                    if s.codec == Codec::Av1 {
                        whole = whole.filter(|d| !starts(d));
                    }
                    if let Some(mut d) = whole {
                        // From here on the player needs those of this film again.
                        if open {
                            broken(&mut d);
                        }
                        let d = [&s.header[..], &d].concat();
                        let d = if s.codec == Codec::Av1 { d } else { with_lengths(&d, s.prefix) };
                        (at, size) = (out.put(&d)?, d.len() as u32);
                        sets = s.header.clone();
                    } else {
                        at += out.bring(*src, v.at, v.size)?;
                    }
                    frames.push(Frame { at, size, pts: tick(s.rank[*n] as usize), key: v.key });
                }
                listen(&mut out, &mut sound, s.seconds(shown.end) + shift)?;
            }
            Part::Make(f) => {
                let m = make.as_deref_mut().unwrap();
                let mut n = f.start;
                let shot = Shot { s, frames: f.clone(), begin: s.seconds(f.start) + shift, place: *place, long: *long };
                m.frames(&shot, &mut |p| {
                    let d = if first.codec == Codec::Av1 { p.data } else { with_lengths(&p.data, first.prefix) };
                    let at = out.put(&d)?;
                    frames.push(Frame { at, size: d.len() as u32, pts: tick(n), key: p.is_keyframe });
                    n += 1;
                    out.step(MADE)?;
                    if n % 30 == 0 { listen(&mut out, &mut sound, s.seconds(n) + shift) } else { Ok(()) }
                })?;
                if n != f.end {
                    return Err(Error::Driver(format!("{} frames of {}", n - f.start, f.len())));
                }
                sets = m.header();
                listen(&mut out, &mut sound, s.seconds(f.end) + shift)?;
            }
        }
    }
    listen(&mut out, &mut sound, f64::MAX)?;

    let end: f64 = pieces.iter().map(|p| films[p.src].seconds(p.frames.end) - films[p.src].seconds(p.frames.start)).sum();
    let mut video = times(&frames, (end * scale as f64).round() as i64);
    video.scale = scale;
    video.side = film.side;
    video.name = "Video".into();
    let copies = parts.iter().any(|p| matches!(p.part, Part::Copy { .. }));
    video.entry = if copies { first.video.entry.clone() } else { recoded(first, &sets, film.side) };
    let tracks: Vec<OutTrack> = std::iter::once(video).chain(sound.into_iter().map(|s| s.0)).collect();
    let size = out.at - begin;
    out.file.write_all(&build_index(&tracks))?;
    out.file.seek(SeekFrom::Start(begin + 8))?;
    out.file.write_all(&size.to_be_bytes())?;
    state.done.store(1000, Ordering::Relaxed);
    Ok(())
}

const MADE: u64 = 1_500_000;

/// Tells a player of HEVC that the film was cut before this whole picture. The coding knows two kinds of the same
/// picture for that; only the number of the kind changes.
fn broken(d: &mut [u8]) {
    for i in 3..d.len() {
        if d[i - 3..i] == [0, 0, 1] && d[i] >> 1 & 63 == 21 {
            d[i] = d[i] & 0x81 | 18 << 1;
        }
    }
}

/// The description of the video with other parameter sets in it.
fn recoded(s: &Source, header: &[u8], side: (u32, u32)) -> Vec<u8> {
    let e = &s.video.entry;
    let mut body = e[8..86].to_vec();
    body[24..26].copy_from_slice(&(side.0 as u16).to_be_bytes());
    body[26..28].copy_from_slice(&(side.1 as u16).to_be_bytes());
    body.extend(config_box(s.codec, header));
    let mut at = 86;
    while at + 8 <= e.len() {
        let n = u32::from_be_bytes(e[at..at + 4].try_into().unwrap()) as usize;
        if n < 8 || at + n > e.len() {
            break;
        }
        // The shape of a point and the kind of colours stay, the rest belonged to the old coding.
        if matches!(&e[at + 4..at + 8], b"pasp" | b"colr") {
            body.extend_from_slice(&e[at..at + n]);
        }
        at += n;
    }
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&e[4..8]);
    out.extend(body);
    out
}

/// Times of decoding and showing for frames in the order they are decoded.
fn times(frames: &[Frame], end: i64) -> OutTrack {
    let mut order: Vec<i64> = frames.iter().map(|f| f.pts).collect();
    order.sort_unstable();
    // Nothing is shown before it is decoded, so all of it is shown a little later.
    let wait = order.iter().zip(frames).map(|(d, f)| d - f.pts).max().unwrap_or(0).max(0);
    let mut t = OutTrack { from: wait, ..Default::default() };
    for (n, f) in frames.iter().enumerate() {
        let next = order.get(n + 1).copied().unwrap_or(end);
        t.samples.push(SampleEntry { offset: f.at, size: f.size, duration: (next - order[n]).max(1) as u32, is_sync: f.key });
        t.later.push((f.pts + wait - order[n]) as u32);
    }
    if t.later.iter().all(|l| *l == 0) {
        t.later.clear();
    }
    t
}
