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

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub src: usize,
    pub frames: Range<usize>,
}

/// How far the work is, seen from outside, and a way to end it early.
#[derive(Default)]
pub struct Progress {
    /// In thousandths.
    pub done: AtomicU32,
    pub stop: AtomicBool,
}

/// Codes frames and sounds anew.
pub trait Make {
    /// Hands over the coded frames in order, the first of them a whole picture. `begin` is when the
    /// first one comes in the new film, in seconds.
    fn frames(&mut self, s: &Source, frames: Range<usize>, begin: f64, each: &mut dyn FnMut(EncodedPacket) -> Result<()>) -> Result<()>;
    /// Parameter sets of what it makes.
    fn header(&self) -> Vec<u8>;
    /// Sound between two moments as AAC frames of 1024 samples, 48 000 a second, in two channels.
    fn sound(&mut self, s: &Source, from: f64, to: f64) -> Result<Vec<Vec<u8>>>;
}

/// The settings of the sound that is made here.
const PLAIN: [u8; 2] = [0x11, 0x90];

/// Two channels of silence in AAC.
const SILENCE: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];
const BLOCK: usize = 8 << 20;

enum Bytes {
    /// A place in a source.
    There(usize, u64, u32),
    Here(Vec<u8>),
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

/// The sound of one track for the whole film, picked so that it never drifts from the picture.
fn gather(films: &[Arc<Source>], pieces: &[Piece], track: usize, scale: u32) -> (Vec<Unit>, u64) {
    let mut out: Vec<Unit> = Vec::new();
    let (mut now, mut begin, mut late) = (0i64, 0.0f64, 0u64);
    let quiet = pieces.iter().all(|p| films[p.src].sound.get(track).is_none_or(|t| ordinary(&t.entry)));
    let wait = |out: &mut Vec<Unit>, now: &mut i64, late: &mut u64, gap: i64| {
        if gap <= 0 {
        } else if quiet {
            for _ in 0..(gap + 512) / 1024 {
                out.push(Unit { bytes: Bytes::Here(SILENCE.to_vec()), len: 1024 });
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
    for p in pieces {
        let s = &films[p.src];
        let (from, to) = (s.seconds(p.frames.start), s.seconds(p.frames.end));
        let end = ((begin + to - from) * scale as f64).round() as i64;
        if let Some(t) = s.sound.get(track) {
            // Where the source has to be so that it lies under the picture.
            let ahead = ((from - begin) * scale as f64).round() as i64;
            let v = &t.samples;
            let len = |n: usize| v.get(n + 1).map_or(t.last as i64, |x| x.pts - v[n].pts).max(1);
            let mut n = v.partition_point(|x| x.pts < now + ahead);
            if n > 0 && now + ahead - v[n - 1].pts <= len(n - 1) / 2 {
                n -= 1;
            }
            if n < v.len() {
                let gap = (v[n].pts - ahead).min(end) - now;
                wait(&mut out, &mut now, &mut late, if gap > len(n) / 2 { gap } else { 0 });
            }
            while n < v.len() && now + len(n) / 2 <= end {
                out.push(Unit { bytes: Bytes::There(p.src, v[n].at, v[n].size), len: len(n) as u32 });
                now += len(n);
                n += 1;
            }
        }
        let gap = end - now - 512;
        wait(&mut out, &mut now, &mut late, gap);
        begin += to - from;
    }
    (out, late)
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

/// `drawn` are the times in the new film, in seconds, at which something lies over the picture.
pub fn write(films: &[Arc<Source>], pieces: &[Piece], drawn: &[Range<f64>], to: &Path, mut make: Option<&mut dyn Make>, state: &Progress) -> Result<()> {
    let first = &films[pieces.first().ok_or_else(|| Error::Mux("empty".into()))?.src];
    let same = pieces.iter().all(|p| films[p.src].video.scale == first.video.scale);
    let scale = if same { first.video.scale } else { 90_000 };

    // What is copied and what is made.
    let mut parts = Vec::new();
    let mut begin = 0.0;
    for p in pieces {
        let s = &films[p.src];
        let t0 = s.seconds(p.frames.start);
        let over: Vec<Range<usize>> = if alike(first, s) {
            // The first frame that comes at a time or behind it.
            let place = |t: f64| {
                let (mut a, mut b) = (p.frames.start, p.frames.end);
                while a < b {
                    let m = (a + b) / 2;
                    if s.seconds(m) - t0 + begin < t - 1e-6 { a = m + 1 } else { b = m }
                }
                a
            };
            drawn.iter().map(|d| place(d.start)..place(d.end)).collect()
        } else {
            vec![p.frames.clone()]
        };
        parts.extend(cut::plan(s, p.frames.clone(), &over).into_iter().map(|x| (p.src, x, begin - t0)));
        begin += s.seconds(p.frames.end) - t0;
    }
    let makes = parts.iter().any(|p| matches!(p.1, Part::Make(_)));
    if makes && make.is_none() {
        return Err(Error::CodecUnsupported(first.codec.label()));
    }

    // The sound: copied if all of it is of one kind.
    let kinds: Vec<_> = pieces.iter().map(|p| &films[p.src].sound).collect();
    let count = kinds.iter().map(|k| k.len()).max().unwrap_or(0);
    let model = kinds.iter().max_by_key(|k| k.len()).copied();
    let single = pieces.iter().all(|p| p.src == pieces[0].src);
    let agree = |n: usize| {
        let m = model.and_then(|m| m.get(n)).map(|t| (aac(&t.entry), t.scale));
        kinds.iter().filter_map(|k| k.get(n)).all(|t| m == Some((aac(&t.entry), t.scale)) && ordinary(&t.entry))
    };
    let mut sound = Vec::new();
    if single || (0..count).all(agree) {
        for n in 0..count {
            let t = &model.unwrap()[n];
            let (units, late) = gather(films, pieces, n, t.scale);
            sound.push((OutTrack { scale: t.scale, entry: t.entry.clone(), name: t.name.clone(), late, ..Default::default() }, units));
        }
    } else if let Some(m) = make.as_deref_mut() {
        let mut units: Vec<Unit> = Vec::new();
        let mut begin = 0.0;
        for p in pieces {
            let s = &films[p.src];
            let (from, to) = (s.seconds(p.frames.start), s.seconds(p.frames.end));
            let want = (((begin + to - from) * 48_000.0 / 1024.0).round() as usize).saturating_sub(units.len());
            // It begins where the sound so far has ended.
            let off = units.len() as f64 * 1024.0 / 48_000.0 - begin;
            let mut v = if s.sound.is_empty() { Vec::new() } else { m.sound(s, from + off, to)? };
            v.resize(want, SILENCE.to_vec());
            units.extend(v.into_iter().map(|d| Unit { bytes: Bytes::Here(d), len: 1024 }));
            begin += to - from;
        }
        let entry = crate::storage::mp4::audio_entry(&PLAIN);
        sound.push((OutTrack { scale: 48_000, entry, name: "Audio".into(), ..Default::default() }, units));
    } else {
        return Err(Error::CodecUnsupported("AAC"));
    }

    let mut file = File::create(to)?;
    let begin = head(&mut file, first.codec)?;
    let weight = |(src, p, _): &(usize, Part, f64)| match p {
        Part::Copy { samples, .. } => films[*src].video.samples[samples.clone()].iter().map(|s| s.size as u64).sum::<u64>(),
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
                    Bytes::Here(d) => (out.put(d)?, d.len() as u32),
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
    for (src, part, shift) in &parts {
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
                m.frames(s, f.clone(), s.seconds(f.start) + shift, &mut |p| {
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
    video.side = (first.w, first.h);
    video.name = "Video".into();
    let copies = parts.iter().any(|p| matches!(p.1, Part::Copy { .. }));
    video.entry = if copies { first.video.entry.clone() } else { recoded(first, &sets) };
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
fn recoded(s: &Source, header: &[u8]) -> Vec<u8> {
    let e = &s.video.entry;
    let mut body = e[8..86].to_vec();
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
