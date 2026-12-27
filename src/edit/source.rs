//! Reads what an MP4 file holds: where every frame lies, when it is shown and how it is coded.

use crate::error::{Error, Result};
use crate::settings::Codec;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Not shown: a frame that is only there for others to be decoded.
pub const NEVER: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: u64,
    pub size: u32,
    /// When it is shown, in units of the track, counted from the start of the film.
    pub pts: i64,
    pub key: bool,
    /// Nothing behind it leans on what came before, so that it can follow anything.
    pub clean: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Track {
    /// Units a second.
    pub scale: u32,
    /// The description of the coding, as it stands in the file.
    pub entry: Vec<u8>,
    pub name: String,
    /// In the order they are decoded.
    pub samples: Vec<Sample>,
    /// Length of the last sample.
    pub last: u32,
}

#[derive(Debug)]
pub struct Source {
    pub path: PathBuf,
    pub codec: Codec,
    pub w: u32,
    pub h: u32,
    /// Parameter sets with start codes, or the AV1 sequence header.
    pub header: Vec<u8>,
    /// Bytes in front of every unit that tell its length.
    pub prefix: usize,
    pub video: Track,
    pub sound: Vec<Track>,
    /// Numbers of the frames in `video.samples`, as they are shown.
    pub shown: Vec<u32>,
    /// The other way round: the place of a sample among the shown ones, or `NEVER`.
    pub rank: Vec<u32>,
    /// The places of the whole pictures among the shown ones.
    pub keys: Vec<u32>,
}

fn bad(s: &str) -> Error {
    Error::Unreadable(s.into())
}

fn n32(d: &[u8], at: usize) -> Result<u32> {
    d.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap())).ok_or_else(|| bad("cut short"))
}

fn n64(d: &[u8], at: usize) -> Result<u64> {
    d.get(at..at + 8).map(|b| u64::from_be_bytes(b.try_into().unwrap())).ok_or_else(|| bad("cut short"))
}

/// The boxes in a piece of the file.
fn boxes(mut d: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let n = n32(d, 0).ok()? as u64;
        let (head, n) = match n {
            0 => (8, d.len() as u64),
            1 => (16, n64(d, 8).ok()?),
            n => (8, n),
        };
        if n < head || n > d.len() as u64 {
            return None;
        }
        let (this, rest) = d.split_at(n as usize);
        d = rest;
        Some((&this[4..8], &this[head as usize..]))
    })
}

fn inner<'a>(d: &'a [u8], path: &[&[u8]]) -> Option<&'a [u8]> {
    path.iter().try_fold(d, |d, name| boxes(d).find(|b| b.0 == *name).map(|b| b.1))
}

/// Finds the index and reads it whole.
fn moov(f: &mut File) -> Result<Vec<u8>> {
    let end = f.metadata()?.len();
    let (mut at, mut parts) = (0u64, false);
    let mut found = None;
    while at + 8 <= end {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(at))?;
        let got = f.read(&mut h)?;
        let (head, n) = match n32(&h, 0)? as u64 {
            0 => (8, end - at),
            1 if got == 16 => (16, n64(&h, 8)?),
            n => (8, n),
        };
        if n < head {
            break;
        }
        match &h[4..8] {
            b"moov" => found = Some((at + head, n - head)),
            b"moof" => parts = true,
            _ => {}
        }
        at = at.saturating_add(n);
    }
    let (at, n) = found.filter(|_| !parts).ok_or_else(|| bad("no index"))?;
    if at + n > end || n > 1 << 30 {
        return Err(bad("no index"));
    }
    let mut v = vec![0; n as usize];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut v)?;
    Ok(v)
}

/// Pairs of 32 bits after a count.
fn table(d: &[u8], width: usize) -> Result<Vec<&[u8]>> {
    let n = n32(d, 4)? as usize;
    let v: Vec<_> = d[8..].chunks_exact(width).take(n).collect();
    if v.len() < n { Err(bad("cut short")) } else { Ok(v) }
}

/// How far the edit list moves the track, in its own units.
fn shift(trak: &[u8], film: u32, scale: u32) -> Result<i64> {
    let Some(e) = inner(trak, &[b"edts", b"elst"]) else { return Ok(0) };
    let long = e.first() == Some(&1);
    let mut wait = 0i64;
    for r in table(e, if long { 20 } else { 12 })? {
        let (length, from) = if long { (n64(r, 0)? as i64, n64(r, 8)? as i64) } else { (n32(r, 0)? as i64, n32(r, 4)? as i32 as i64) };
        if from >= 0 {
            // What lies behind a second cut is not looked at: hardly any program writes one.
            return Ok(wait * scale as i64 / film.max(1) as i64 - from);
        }
        wait += length;
    }
    Ok(0)
}

fn track(trak: &[u8], film: u32) -> Result<Track> {
    let mdia = inner(trak, &[b"mdia"]).ok_or_else(|| bad("no media"))?;
    let mdhd = inner(mdia, &[b"mdhd"]).ok_or_else(|| bad("no media"))?;
    let scale = n32(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?.max(1);
    let stbl = inner(mdia, &[b"minf", b"stbl"]).ok_or_else(|| bad("no samples"))?;
    let part = |n: &[u8]| inner(stbl, &[n]);
    let need = |n: &[u8]| part(n).ok_or_else(|| bad("no samples"));

    let stsd = need(b"stsd")?;
    let n = n32(stsd, 8)? as usize;
    let entry = stsd.get(8..8 + n).ok_or_else(|| bad("cut short"))?.to_vec();
    let name = inner(mdia, &[b"hdlr"]).and_then(|h| h.get(24..)).map_or(String::new(), |b| {
        String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or_default()).into_owned()
    });

    let stsz = need(b"stsz")?;
    let (same, count) = (n32(stsz, 4)?, n32(stsz, 8)? as usize);
    if count > 50_000_000 || same == 0 && stsz.len() < 12 + count * 4 {
        return Err(bad("cut short"));
    }
    let size = |i: usize| if same > 0 { same } else { u32::from_be_bytes(stsz[12 + i * 4..16 + i * 4].try_into().unwrap()) };

    let chunks: Vec<u64> = match (part(b"co64"), part(b"stco")) {
        (Some(c), _) => table(c, 8)?.iter().map(|b| n64(b, 0)).collect::<Result<_>>()?,
        (_, Some(c)) => table(c, 4)?.iter().map(|b| n32(b, 0).map(u64::from)).collect::<Result<_>>()?,
        _ => return Err(bad("no samples")),
    };
    let runs = table(need(b"stsc")?, 12)?;
    let mut samples = Vec::with_capacity(count);
    'all: for (i, r) in runs.iter().enumerate() {
        let from = n32(r, 0)?.max(1) as usize - 1;
        let to = runs.get(i + 1).map_or(Ok(chunks.len()), |r| n32(r, 0).map(|n| n.max(1) as usize - 1))?;
        // Only one way of coding a track is understood.
        if n32(r, 8)? != 1 {
            return Err(bad("several codings"));
        }
        for c in from..to.min(chunks.len()) {
            let mut at = chunks[c];
            for _ in 0..n32(r, 4)? {
                if samples.len() == count {
                    break 'all;
                }
                let n = size(samples.len());
                samples.push(Sample { at, size: n, pts: 0, key: true, clean: true });
                at += n as u64;
            }
        }
    }
    if samples.len() < count || count == 0 {
        return Err(bad("no samples"));
    }

    let (mut i, mut t, mut last) = (0, shift(trak, film, scale)?, 1);
    for r in table(need(b"stts")?, 8)? {
        last = n32(r, 4)?;
        for _ in 0..n32(r, 0)? {
            if let Some(s) = samples.get_mut(i) {
                s.pts = t;
            }
            (i, t) = (i + 1, t + last as i64);
        }
    }
    if let Some(c) = part(b"ctts") {
        let mut i = 0;
        for r in table(c, 8)? {
            for _ in 0..n32(r, 0)? {
                if let Some(s) = samples.get_mut(i) {
                    s.pts += n32(r, 4)? as i32 as i64;
                }
                i += 1;
            }
        }
    }
    if let Some(k) = part(b"stss") {
        samples.iter_mut().for_each(|s| s.key = false);
        for r in table(k, 4)? {
            if let Some(s) = samples.get_mut((n32(r, 0)? as usize).wrapping_sub(1)) {
                s.key = true;
            }
        }
    }
    Ok(Track { scale, entry, name, samples, last: last.max(1) })
}

/// Parameter sets out of an avcC or hvcC record, and the bytes that tell a length.
fn sets(rec: &[u8], codec: Codec) -> Option<(Vec<u8>, usize)> {
    let mut out = Vec::new();
    let mut take = |at: &mut usize| {
        let n = u16::from_be_bytes(rec.get(*at..*at + 2)?.try_into().ok()?) as usize;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(rec.get(*at + 2..*at + 2 + n)?);
        *at += 2 + n;
        Some(())
    };
    let prefix = if codec == Codec::H264 {
        let mut at = 6;
        for _ in 0..rec.get(5)? & 31 {
            take(&mut at)?;
        }
        at += 1;
        for _ in 0..*rec.get(at - 1)? {
            take(&mut at)?;
        }
        rec.get(4)? & 3
    } else {
        let mut at = 23;
        for _ in 0..*rec.get(22)? {
            let n = u16::from_be_bytes(rec.get(at + 1..at + 3)?.try_into().ok()?);
            at += 3;
            for _ in 0..n {
                take(&mut at)?;
            }
        }
        rec.get(21)? & 3
    };
    Some((out, prefix as usize + 1))
}

/// The places of the whole pictures among the shown frames.
pub fn keys(video: &Track, shown: &[u32]) -> Vec<u32> {
    (0..shown.len() as u32).filter(|n| video.samples[shown[*n as usize] as usize].key).collect()
}

/// Whether a whole picture of H.264 is one of the strict kind. Its head is enough to tell.
fn clean(f: &mut File, s: &Sample, prefix: usize) -> bool {
    let mut at = 0;
    for _ in 0..16 {
        let mut h = [0u8; 5];
        let h = &mut h[..prefix + 1];
        if at + h.len() as u64 > s.size as u64 || f.seek(SeekFrom::Start(s.at + at)).is_err() || f.read_exact(h).is_err() {
            return false;
        }
        match h[prefix] & 31 {
            5 => return true,
            1..=4 => return false,
            _ => at += prefix as u64 + h[..prefix].iter().fold(0u64, |n, b| n << 8 | *b as u64),
        }
    }
    false
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let index = moov(&mut File::open(path)?)?;
        let mvhd = inner(&index, &[b"mvhd"]).ok_or_else(|| bad("no index"))?;
        let film = n32(mvhd, if mvhd.first() == Some(&1) { 20 } else { 12 })?;
        let (mut video, mut sound) = (None, Vec::new());
        for (name, trak) in boxes(&index) {
            if name != b"trak" {
                continue;
            }
            let number = inner(trak, &[b"tkhd"]).and_then(|t| n32(t, if t.first() == Some(&1) { 20 } else { 12 }).ok());
            match inner(trak, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) {
                Some(b"vide") if video.is_none() => video = Some(track(trak, film)?),
                // A track without a single sample is nothing to be stopped by.
                Some(b"soun") => sound.extend(track(trak, film).ok().map(|t| (number, t))),
                _ => {}
            }
        }
        // The order in the file is of no meaning, the numbers are.
        sound.sort_by_key(|s| s.0);
        let video = video.ok_or_else(|| bad("no video"))?;
        let e = &video.entry;
        let (codec, name): (_, &[u8]) = match e.get(4..8) {
            Some(b"avc1" | b"avc3") => (Codec::H264, b"avcC"),
            Some(b"hvc1" | b"hev1") => (Codec::Hevc, b"hvcC"),
            Some(b"av01") => (Codec::Av1, b"av1C"),
            _ => return Err(bad("unknown codec")),
        };
        let rec = e.get(86..).and_then(|b| inner(b, &[name])).ok_or_else(|| bad("no codec settings"))?;
        let (header, prefix) = if codec == Codec::Av1 {
            (rec.get(4..).unwrap_or_default().to_vec(), 0)
        } else {
            sets(rec, codec).ok_or_else(|| bad("no codec settings"))?
        };
        let side = |at: usize| u16::from_be_bytes([e[at], e[at + 1]]) as u32;
        let (w, h) = (side(32), side(34));

        let mut video = video;
        if codec == Codec::H264 {
            // Some films have whole pictures behind which a player still goes by older settings.
            let mut f = File::open(path)?;
            for s in video.samples.iter_mut().filter(|s| s.key) {
                s.clean = clean(&mut f, s, prefix);
            }
        }
        let mut shown: Vec<u32> = (0..video.samples.len() as u32).filter(|n| video.samples[*n as usize].pts >= 0).collect();
        shown.sort_by_key(|n| video.samples[*n as usize].pts);
        if shown.is_empty() {
            return Err(bad("no video"));
        }
        let mut rank = vec![NEVER; video.samples.len()];
        for (r, n) in shown.iter().enumerate() {
            rank[*n as usize] = r as u32;
        }
        let keys = keys(&video, &shown);
        Ok(Self { keys, path: path.into(), codec, w, h, header, prefix, video, sound: sound.into_iter().map(|s| s.1).collect(), shown, rank })
    }

    pub fn frames(&self) -> usize {
        self.shown.len()
    }

    /// When a shown frame begins, in units of the video. The one behind the last is the end.
    pub fn time(&self, frame: usize) -> i64 {
        match self.shown.get(frame) {
            Some(n) => self.video.samples[*n as usize].pts,
            None => self.video.samples[self.shown[self.shown.len() - 1] as usize].pts + self.video.last as i64,
        }
    }

    pub fn seconds(&self, frame: usize) -> f64 {
        self.time(frame) as f64 / self.video.scale as f64
    }

    /// The frame that is on the screen at a time.
    pub fn frame_at(&self, seconds: f64) -> usize {
        let t = (seconds * self.video.scale as f64).round() as i64;
        self.shown.partition_point(|n| self.video.samples[*n as usize].pts <= t).max(1) - 1
    }

    /// Frames a second, to the nearest whole number.
    pub fn fps(&self) -> u32 {
        let long = self.seconds(self.frames()) - self.seconds(0);
        (self.frames() as f64 / long.max(0.001)).round().clamp(1.0, 480.0) as u32
    }

    /// Bits a second of the picture.
    pub fn rate(&self) -> u64 {
        let all: u64 = self.video.samples.iter().map(|s| s.size as u64).sum();
        (all as f64 * 8.0 / (self.seconds(self.frames()) - self.seconds(0)).max(0.1)) as u64
    }

    /// Whether frames are shown in another order than they are decoded in.
    pub fn mixed(&self) -> bool {
        !self.shown.is_sorted()
    }

    /// The last sample up to `n` that decoding can begin with.
    pub fn key_before(&self, n: usize) -> usize {
        (0..=n.min(self.video.samples.len() - 1)).rev().find(|n| self.video.samples[*n].key).unwrap_or(0)
    }

    /// Reads a sample the way a decoder takes it.
    pub fn read(&self, f: &mut File, n: usize) -> Result<Vec<u8>> {
        let s = self.video.samples[n];
        let mut v = vec![0; s.size as usize];
        f.seek(SeekFrom::Start(s.at))?;
        f.read_exact(&mut v)?;
        Ok(if self.codec == Codec::Av1 { v } else { with_codes(&v, self.prefix) })
    }
}

/// Whether a picture of AV1 brings along what is needed to begin with it.
pub fn starts(d: &[u8]) -> bool {
    let mut at = 0;
    while let Some(head) = d.get(at) {
        match head >> 3 & 15 {
            1 => return true,
            3 | 4 | 6 => return false,
            _ => {}
        }
        // Without a length it is the last one.
        if head & 2 == 0 {
            return false;
        }
        at += 1 + (head >> 2 & 1) as usize;
        let (mut n, mut shift) = (0usize, 0);
        while let Some(b) = d.get(at) {
            at += 1;
            n |= ((b & 127) as usize) << shift;
            shift += 7;
            if b & 128 == 0 || shift > 28 {
                break;
            }
        }
        at += n;
    }
    false
}

/// From lengths to start codes.
pub fn with_codes(d: &[u8], prefix: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len() + 16);
    let mut at = 0;
    while at + prefix <= d.len() {
        let n = d[at..at + prefix].iter().fold(0usize, |n, b| n << 8 | *b as usize);
        at += prefix;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&d[at..(at + n).min(d.len())]);
        at += n;
    }
    out
}

/// From start codes to lengths.
pub fn with_lengths(d: &[u8], prefix: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len() + 16);
    for n in crate::storage::split_annex_b_nals(d) {
        out.extend_from_slice(&(n.len() as u32).to_be_bytes()[4 - prefix..]);
        out.extend_from_slice(n);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_av1_is_looked_into() {
        // The mark between pictures, then the sequence, then a frame; and one without the sequence.
        assert!(starts(&[0x12, 0, 0x0A, 2, 7, 8, 0x32, 1, 5]));
        assert!(!starts(&[0x12, 0, 0x32, 1, 5]));
        assert!(!starts(&[]));
    }

    #[test]
    fn lengths_and_start_codes_say_the_same() {
        let d = [0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 9];
        let c = with_codes(&d, 4);
        assert_eq!(c, [0, 0, 0, 1, 0x65, 1, 0, 0, 0, 1, 9]);
        assert_eq!(with_lengths(&c, 4), d);
        assert_eq!(with_lengths(&c, 2), [0, 2, 0x65, 1, 0, 1, 9]);
    }
}
